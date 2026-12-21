//! The plugin process as core extension points: the same traits as built-in extensions, so
//! the core does not distinguish between them.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use kinovna_extensions::events::{DomainEvent, EventKind, EventSink};
use kinovna_extensions::host::{
    AccountLink, AccountLinkStart, AccountStatus, ItemInfo, UserSettingsCheck,
};
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::links::{LinkResolver, LinkSourceSpec, ResolvedLink};
use kinovna_extensions::metadata::{
    ImageRef, ItemMetadata, MetadataCandidate, MetadataProvider, MetadataSpec, PersonMetadata,
    SearchQuery,
};
use kinovna_extensions::pages::{PageDef, PageHandler, PluginPages};
use kinovna_extensions::parser::{ParsedName, PluginNameParser};
use kinovna_extensions::playback::{RemotePosition, ResumeProvider};
use kinovna_extensions::settings::{Section, SettingDef, SettingGroup, SettingType, VisibleIf};
use kinovna_extensions::subtitle::{SubtitleCandidate, SubtitleFile, SubtitleProvider};
use kinovna_extensions::tasks::{ScheduledTask, TaskOutcome};
use kinovna_extensions::types::{ExternalId, FileRef, ItemKind, ItemRef, Lang, UserCtx};
use kinovna_extensions::ui::{
    ActionResult, HomeBlockProvider, ItemActionProvider, TrackAction, TrackTarget, UiAction,
    UiBlock,
};
use kinovna_extensions::{
    DEFAULT_CALL_TIMEOUT, ExtError, ExtResult, PluginExtensions, PluginPermission,
    UserSettingGroup, async_trait,
};
use kinovna_plugin_sdk::protocol::{PluginInfo, SettingKind, SettingSpec, methods};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::host::StandardHost;
use crate::process::PluginProcess;

/// Longest run of a scheduled plugin job.
const TASK_TIMEOUT: Duration = Duration::from_secs(6 * 3600);

async fn call<T: DeserializeOwned>(
    process: &Arc<PluginProcess>,
    method: &str,
    params: Value,
    timeout: Duration,
) -> ExtResult<T> {
    let value = process.call(method, params, timeout).await?;
    serde_json::from_value(value)
        .map_err(|e| ExtError::Invalid(format!("plugin {} sent invalid {method}: {e}", process.id)))
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

struct Sink {
    process: Arc<PluginProcess>,
    events: Vec<EventKind>,
}

#[async_trait]
impl EventSink for Sink {
    fn id(&self) -> &str {
        &self.process.id
    }
    fn subscribes(&self) -> &[EventKind] {
        &self.events
    }
    async fn on_event(&self, event: &DomainEvent) -> ExtResult<()> {
        call::<Value>(
            &self.process,
            methods::EVENT,
            json!({ "event": event }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
        .map(|_| ())
    }
}

struct Home {
    process: Arc<PluginProcess>,
    id: String,
    order: i32,
}

#[async_trait]
impl HomeBlockProvider for Home {
    fn id(&self) -> &str {
        &self.id
    }
    fn order(&self) -> i32 {
        self.order
    }
    async fn blocks(&self, ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        call(
            &self.process,
            methods::HOME_BLOCKS,
            json!({ "ctx": ctx }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
}

struct Actions {
    process: Arc<PluginProcess>,
    /// `capabilities.item_actions`
    items: bool,
    /// `capabilities.track_actions`
    tracks: bool,
}

#[async_trait]
impl ItemActionProvider for Actions {
    fn id(&self) -> &str {
        &self.process.id
    }
    async fn actions(&self, ctx: &UserCtx, item: &ItemRef) -> ExtResult<Vec<UiAction>> {
        if !self.items {
            return Ok(Vec::new());
        }
        call(
            &self.process,
            methods::ITEM_ACTIONS,
            json!({ "ctx": ctx, "item": item }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
    async fn invoke(
        &self,
        ctx: &UserCtx,
        action_id: &str,
        item: &ItemRef,
        input: Value,
    ) -> ExtResult<ActionResult> {
        call(
            &self.process,
            methods::INVOKE_ACTION,
            json!({ "ctx": ctx, "action_id": action_id, "item": item, "input": input }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
    async fn track_actions(&self, ctx: &UserCtx, item: &ItemRef) -> ExtResult<Vec<TrackAction>> {
        if !self.tracks {
            return Ok(Vec::new());
        }
        call(
            &self.process,
            methods::TRACK_ACTIONS,
            json!({ "ctx": ctx, "item": item }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
    async fn invoke_track(
        &self,
        ctx: &UserCtx,
        action_id: &str,
        item: &ItemRef,
        track: &TrackTarget,
        input: Value,
    ) -> ExtResult<ActionResult> {
        call(
            &self.process,
            methods::INVOKE_TRACK_ACTION,
            json!({ "ctx": ctx, "action_id": action_id, "item": item, "track": track, "input": input }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
}

struct Task {
    process: Arc<PluginProcess>,
    host: Arc<StandardHost>,
    id: String,
    name: String,
    description: String,
    schedule: String,
}

#[async_trait]
impl ScheduledTask for Task {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn description(&self) -> &str {
        &self.description
    }
    fn default_schedule(&self) -> &str {
        &self.schedule
    }
    async fn run(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        let run_id = Uuid::now_v7();
        let mut updates = self.host.watch_progress(run_id);
        let fut = call::<TaskOutcome>(
            &self.process,
            methods::RUN_TASK,
            json!({ "task": { "task_id": self.id, "run_id": run_id } }),
            TASK_TIMEOUT,
        );
        tokio::pin!(fut);
        loop {
            tokio::select! {
                result = &mut fut => return result,
                Some(p) = updates.recv() => progress.report(p.clamp(0.0, 1.0)),
            }
        }
    }
}

struct Check {
    process: Arc<PluginProcess>,
}

#[async_trait]
impl UserSettingsCheck for Check {
    async fn check(&self, user_id: Uuid, values: &HashMap<String, Value>) -> ExtResult<String> {
        call(
            &self.process,
            methods::CHECK_USER_SETTINGS,
            json!({ "user_id": user_id, "values": values }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
}

/// Positions are resolved when playback starts – a slow service must not delay it.
const RESUME_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(2500);

struct Resume {
    process: Arc<PluginProcess>,
    name: String,
}

#[async_trait]
impl ResumeProvider for Resume {
    fn id(&self) -> &str {
        &self.process.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    async fn position(&self, user_id: Uuid, item: &ItemInfo) -> ExtResult<Option<RemotePosition>> {
        call(
            &self.process,
            methods::PLAYBACK_RESUME,
            json!({ "user_id": user_id, "item": item }),
            RESUME_TIMEOUT,
        )
        .await
    }
}

struct Account {
    process: Arc<PluginProcess>,
}

#[async_trait]
impl AccountLink for Account {
    async fn status(&self, user_id: Uuid) -> ExtResult<AccountStatus> {
        self.user_call(methods::ACCOUNT_STATUS, user_id).await
    }
    async fn start(&self, user_id: Uuid) -> ExtResult<AccountLinkStart> {
        self.user_call(methods::ACCOUNT_START, user_id).await
    }
    async fn poll(&self, user_id: Uuid) -> ExtResult<AccountStatus> {
        self.user_call(methods::ACCOUNT_POLL, user_id).await
    }
    async fn disconnect(&self, user_id: Uuid) -> ExtResult<()> {
        self.user_call(methods::ACCOUNT_DISCONNECT, user_id).await
    }
}

impl Account {
    async fn user_call<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        user_id: Uuid,
    ) -> ExtResult<T> {
        call(
            &self.process,
            method,
            json!({ "user_id": user_id }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
}

/// A direct link from a service is resolved when playback starts: the service (login, API) must
/// respond quickly, otherwise the player would wait.
const LINK_TIMEOUT: Duration = Duration::from_secs(20);

struct Links {
    process: Arc<PluginProcess>,
    sources: Vec<LinkSourceSpec>,
}

#[async_trait]
impl LinkResolver for Links {
    fn sources(&self) -> &[LinkSourceSpec] {
        &self.sources
    }
    async fn resolve(
        &self,
        source: &str,
        user_id: Option<Uuid>,
        input: &Value,
    ) -> ExtResult<ResolvedLink> {
        call(
            &self.process,
            methods::SOURCE_RESOLVE,
            json!({ "source": source, "user_id": user_id, "input": input }),
            LINK_TIMEOUT,
        )
        .await
    }
}

/// Searching and loading a title can take a while (a source with a large index, another service for descriptions).
const METADATA_TIMEOUT: Duration = Duration::from_secs(45);

struct Metadata {
    process: Arc<PluginProcess>,
    spec: MetadataSpec,
}

#[async_trait]
impl MetadataProvider for Metadata {
    fn id(&self) -> &str {
        &self.spec.id
    }
    fn name(&self) -> &str {
        &self.spec.name
    }
    fn supports(&self) -> &[ItemKind] {
        &self.spec.kinds
    }
    fn per_language(&self) -> bool {
        self.spec.languages
    }
    async fn search(&self, q: &SearchQuery) -> ExtResult<Vec<MetadataCandidate>> {
        call(
            &self.process,
            methods::METADATA_SEARCH,
            json!({ "query": q }),
            METADATA_TIMEOUT,
        )
        .await
    }
    async fn fetch(&self, id: &ExternalId, lang: &Lang) -> ExtResult<ItemMetadata> {
        call(
            &self.process,
            methods::METADATA_FETCH,
            json!({ "id": id, "lang": lang }),
            METADATA_TIMEOUT,
        )
        .await
    }
    async fn images(&self, id: &ExternalId) -> ExtResult<Vec<ImageRef>> {
        call(
            &self.process,
            methods::METADATA_IMAGES,
            json!({ "id": id }),
            METADATA_TIMEOUT,
        )
        .await
    }
    async fn person(&self, id: &str, lang: &Lang) -> ExtResult<PersonMetadata> {
        if !self.spec.people {
            return Err(ExtError::Unsupported("provider has no people".into()));
        }
        call(
            &self.process,
            methods::METADATA_PERSON,
            json!({ "id": id, "lang": lang }),
            METADATA_TIMEOUT,
        )
        .await
    }
    async fn check(
        &self,
        _settings: &dyn kinovna_extensions::host::SettingsView,
    ) -> ExtResult<String> {
        Ok(format!(
            "{} is provided by the plugin {}",
            self.spec.name, self.process.id
        ))
    }
}

struct Parser {
    process: Arc<PluginProcess>,
    priority: i32,
}

#[async_trait]
impl PluginNameParser for Parser {
    fn id(&self) -> &str {
        &self.process.id
    }
    fn priority(&self) -> i32 {
        self.priority
    }
    async fn parse(&self, path: &str) -> ExtResult<Option<ParsedName>> {
        call(
            &self.process,
            methods::PARSER_PARSE,
            json!({ "path": path }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
}

struct Subtitles {
    process: Arc<PluginProcess>,
}

#[async_trait]
impl SubtitleProvider for Subtitles {
    fn id(&self) -> &str {
        &self.process.id
    }
    async fn search(
        &self,
        item: &ItemRef,
        file: &FileRef,
        langs: &[Lang],
    ) -> ExtResult<Vec<SubtitleCandidate>> {
        call(
            &self.process,
            methods::SUBTITLES_SEARCH,
            json!({ "item": item, "file": file, "langs": langs }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
    async fn download(&self, candidate: &SubtitleCandidate) -> ExtResult<SubtitleFile> {
        call(
            &self.process,
            methods::SUBTITLES_DOWNLOAD,
            json!({ "candidate": candidate }),
            DEFAULT_CALL_TIMEOUT,
        )
        .await
    }
}

/// Longest call from a UI page (file operations etc.; long things belong in jobs).
const UI_CALL_TIMEOUT: Duration = Duration::from_secs(60);

struct Pages {
    process: Arc<PluginProcess>,
}

#[async_trait]
impl PageHandler for Pages {
    async fn call(
        &self,
        ctx: &UserCtx,
        page: &str,
        method: &str,
        params: Value,
    ) -> ExtResult<Value> {
        call(
            &self.process,
            methods::UI_CALL,
            json!({ "ctx": ctx, "page": page, "method": method, "params": params }),
            UI_CALL_TIMEOUT,
        )
        .await
    }
}

/// Pages from `initialize`: valid ID, permissions only from its own (`plugin.<id>.*`).
fn page_defs(info: &PluginInfo) -> Vec<PageDef> {
    let id = &info.id;
    info.capabilities
        .pages
        .iter()
        .filter(|p| {
            let ok = !p.id.is_empty()
                && p.id.len() <= 40
                && p.id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
                && !p.entry.is_empty();
            if !ok {
                tracing::warn!(plugin = %id, page = %p.id, "invalid page ignored");
            }
            ok
        })
        .map(|p| {
            let own = p
                .permission
                .as_deref()
                .filter(|key| info.user_permissions.iter().any(|u| u.key == *key));
            if p.permission.is_some() && own.is_none() {
                tracing::warn!(plugin = %id, page = %p.id, "page permission not declared, using plugin use");
            }
            PageDef {
                id: p.id.clone(),
                title: p.title.clone(),
                icon: p.icon.clone(),
                area: p.area,
                order: p.order,
                permission: format!("plugin.{id}.{}", own.unwrap_or("use")),
                entry: p.entry.clone(),
            }
        })
        .collect()
}

/// Plugin settings as a registry definition (keys outside `plugin.<id>.` are skipped).
fn setting_defs(plugin_id: &str, group: &'static str, specs: &[SettingSpec]) -> Vec<SettingDef> {
    let prefix = format!("plugin.{plugin_id}.");
    specs
        .iter()
        .filter(|s| {
            let ok = s.key.starts_with(&prefix);
            if !ok {
                tracing::warn!(
                    plugin = plugin_id,
                    key = s.key,
                    "setting outside the plugin namespace ignored"
                );
            }
            ok
        })
        .map(|s| SettingDef {
            key: leak(s.key.clone()),
            group,
            title: leak(s.title.clone()),
            description: leak(s.description.clone()),
            ty: match &s.kind {
                SettingKind::String { max_len } => SettingType::String {
                    min_len: 0,
                    max_len: max_len.unwrap_or(4096),
                },
                SettingKind::Url { allow_empty } => SettingType::Url {
                    allow_empty: *allow_empty,
                },
                SettingKind::Integer { min, max } => SettingType::Integer {
                    min: *min,
                    max: *max,
                },
                SettingKind::Bool => SettingType::Bool,
                SettingKind::Enum { values, .. } => SettingType::Enum(Box::leak(
                    values
                        .iter()
                        .map(|v| leak(v.clone()))
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                )),
            },
            default: s.default.clone(),
            secret: s.secret,
            section: s.section.as_ref().map(|sec| Section {
                title: leak(sec.title.clone()),
                description: leak(sec.description.clone()),
            }),
            labels: match &s.kind {
                SettingKind::Enum { labels, .. } if !labels.is_empty() => Box::leak(
                    labels
                        .iter()
                        .map(|l| leak(l.clone()))
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                ),
                _ => &[],
            },
            visible_if: s.visible_if.as_ref().map(|cond| VisibleIf {
                key: leak(cond.key.clone()),
                values: Box::leak(
                    cond.values
                        .iter()
                        .map(|v| leak(v.clone()))
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                ),
            }),
        })
        .collect()
}

/// Extension points of a running plugin according to what it announced in `initialize`.
pub fn extensions(
    process: &Arc<PluginProcess>,
    info: &PluginInfo,
    host: &Arc<StandardHost>,
) -> PluginExtensions {
    let caps = &info.capabilities;
    let id = &info.id;
    let group_id = leak(format!("plugin.{id}"));
    let group = SettingGroup {
        id: group_id,
        title: leak(info.name.clone()),
        description: leak(info.description.clone()),
        order: 200,
    };
    let mut ext = PluginExtensions::default();
    // plugin usage: only for plugins with something for the user
    let user_facing = !info.user_settings.is_empty()
        || caps.account_link
        || caps.item_actions
        || caps.track_actions
        || caps.home_blocks.is_some()
        || !caps.pages.is_empty();
    let permission = |key: String, title: String, description: String| PluginPermission {
        plugin_id: id.clone(),
        plugin_name: info.name.clone(),
        key,
        title,
        description,
    };
    if user_facing {
        ext.permissions.push(permission(
            format!("plugin.{id}.use"),
            format!("Use {}", info.name),
            "Own settings and account in My plugins, actions and rows of the plugin.".into(),
        ));
    }
    for p in &info.user_permissions {
        let declared = permission(
            format!("plugin.{id}.{}", p.key),
            p.title.clone(),
            p.description.clone(),
        );
        // the plugin own `use` replaces the automatic one (a key in the catalog must be unique once)
        match ext.permissions.iter_mut().find(|e| e.key == declared.key) {
            Some(existing) => *existing = declared,
            None => ext.permissions.push(declared),
        }
    }
    if !caps.events.is_empty() {
        ext.sinks.push(Arc::new(Sink {
            process: Arc::clone(process),
            events: caps.events.clone(),
        }));
    }
    if let Some(order) = caps.home_blocks {
        ext.home_blocks.push(Arc::new(Home {
            process: Arc::clone(process),
            id: format!("plugin.{id}.home"),
            order,
        }));
    }
    if caps.item_actions || caps.track_actions {
        ext.item_actions.push(Arc::new(Actions {
            process: Arc::clone(process),
            items: caps.item_actions,
            tracks: caps.track_actions,
        }));
    }
    if caps.resume {
        ext.resume.push(Arc::new(Resume {
            process: Arc::clone(process),
            name: info.name.clone(),
        }));
    }
    if caps.subtitles {
        ext.subtitles.push(Arc::new(Subtitles {
            process: Arc::clone(process),
        }));
    }
    // a metadata source must not pass itself off as the built-in TMDB
    if let Some(spec) = caps
        .metadata
        .clone()
        .filter(|s| !s.id.is_empty() && s.id != "tmdb")
    {
        ext.metadata.push(Arc::new(Metadata {
            process: Arc::clone(process),
            spec,
        }));
    }
    if let Some(spec) = &caps.parser {
        ext.parsers.push(Arc::new(Parser {
            process: Arc::clone(process),
            priority: spec.priority,
        }));
    }
    // a plugin does not override the built-in providers (TMDB, IMDb, TVDB)
    for spec in &caps.external_ids {
        let valid = (2..=32).contains(&spec.provider.len())
            && spec
                .provider
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if valid && !matches!(spec.provider.as_str(), "tmdb" | "imdb" | "tvdb") {
            ext.external_ids.push(Arc::new(spec.clone()));
        }
    }
    if !caps.sources.is_empty() {
        ext.links.push(Arc::new(Links {
            process: Arc::clone(process),
            sources: caps.sources.clone(),
        }));
    }
    for task in &caps.tasks {
        // jobs always in the plugin namespace
        let task_id = if task.id.starts_with(&format!("plugin.{id}.")) {
            task.id.clone()
        } else {
            format!("plugin.{id}.{}", task.id)
        };
        ext.tasks.push(Arc::new(Task {
            process: Arc::clone(process),
            host: Arc::clone(host),
            id: task_id,
            name: task.name.clone(),
            description: task.description.clone(),
            schedule: task.default_schedule.clone(),
        }));
    }
    let pages = page_defs(info);
    if !pages.is_empty() {
        ext.pages = Some(PluginPages {
            plugin_name: info.name.clone(),
            pages,
            handler: Arc::new(Pages {
                process: Arc::clone(process),
            }),
        });
    }
    let settings = setting_defs(id, group_id, &info.settings);
    if !settings.is_empty() {
        ext.settings = Some((group.clone(), settings));
    }
    let user_settings = setting_defs(id, group_id, &info.user_settings);
    if !user_settings.is_empty() || caps.account_link {
        ext.user_settings = Some(UserSettingGroup {
            group,
            defs: user_settings,
            check: caps.user_settings_check.then(|| {
                Arc::new(Check {
                    process: Arc::clone(process),
                }) as Arc<dyn UserSettingsCheck>
            }),
            account: caps.account_link.then(|| {
                Arc::new(Account {
                    process: Arc::clone(process),
                }) as Arc<dyn AccountLink>
            }),
        });
    }
    ext
}
