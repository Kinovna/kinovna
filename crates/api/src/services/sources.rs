//! Building `ResolvedSource`: the provider from the registry, the stored source and the transformation
//! (manual choice > rule > automatic detection, server specification 5.24).

use std::collections::BTreeMap;
use std::sync::Arc;

use kinovna_db::files::FileRow;
use kinovna_db::roots::{self, RootRow};
use kinovna_db::transforms::{self as db_transforms, RuleRow};
use kinovna_domain::crypto::Keyring;
use kinovna_domain::transform::{Choice, Rule, RuleScope, SourceLocation, choose};
use kinovna_extensions::links::ResolvedLink;
use kinovna_extensions::source::{SourceInfo, SourceProvider, SourceSpec, StoredSource};
use kinovna_extensions::transform::TransformConfig;
use kinovna_extensions::{ExtError, with_timeout};
use kinovna_media::source::ResolvedSource;
use kinovna_media::transformed::TransformedSource;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::links;
use crate::state::AppState;

const SOURCE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

pub const LOCAL: &str = "local";
pub const HTTP: &str = "http";

/// Manual transformation choice (when adding a source or testing).
pub struct ManualTransform {
    pub transform_id: String,
    pub config: Value,
}

/// Source with information about where its transformation comes from.
pub struct Prepared {
    pub source: Arc<ResolvedSource>,
    pub info: SourceInfo,
    pub transform_id: Option<String>,
    pub rule_id: Option<Uuid>,
    /// Manual transformation configuration (stored with the file). `None` for a rule.
    pub manual_config: Option<Value>,
}

pub fn ext_error(field: &str, err: ExtError) -> AppError {
    match err {
        ExtError::NotFound => AppError::field(field, "file does not exist"),
        ExtError::Unavailable(m) => AppError::Unavailable(m),
        ExtError::Timeout(_) => AppError::Unavailable("source did not respond in time".into()),
        other => AppError::field(field, other.to_string()),
    }
}

/// Local source configuration including `mount_path` (filled in by the core, never by the client).
pub fn local_config(root: &RootRow, rel_path: &str) -> Value {
    json!({ "root_id": root.id, "rel_path": rel_path, "mount_path": root.mount_path })
}

pub fn http_config(url: &str, headers: &BTreeMap<String, String>) -> Value {
    json!({ "url": url, "headers": headers })
}

pub fn rule_from_row(row: &RuleRow) -> Option<Rule> {
    let scope = match row.scope.as_str() {
        "global" => RuleScope::Global,
        "root" => RuleScope::Root(row.scope_value.as_deref()?.parse().ok()?),
        "http_domain" => RuleScope::HttpDomain(row.scope_value.clone()?),
        _ => return None,
    };
    Some(Rule {
        id: row.id,
        transform_id: row.transform_id.clone(),
        scope,
        auto_detect: row.auto_detect,
        priority: row.priority,
        enabled: row.enabled,
    })
}

pub fn decrypt_config(keyring: &Keyring, ciphertext: &[u8]) -> AppResult<Value> {
    let plain = keyring
        .decrypt(&String::from_utf8_lossy(ciphertext))
        .map_err(AppError::internal)?;
    serde_json::from_slice(&plain).map_err(AppError::internal)
}

pub fn encrypt_config(keyring: &Keyring, config: &Value) -> Vec<u8> {
    keyring.encrypt(config.to_string().as_bytes()).into_bytes()
}

/// HTTP headers: (name, value). Values are secret, stored encrypted.
pub fn decrypt_headers(
    keyring: &Keyring,
    ciphertext: Option<&[u8]>,
) -> AppResult<BTreeMap<String, String>> {
    match ciphertext {
        None => Ok(BTreeMap::new()),
        Some(c) => serde_json::from_value(decrypt_config(keyring, c)?).map_err(AppError::internal),
    }
}

/// Validates header names and values (no CR/LF, valid names).
pub fn check_headers(headers: &BTreeMap<String, String>) -> AppResult<()> {
    for (name, value) in headers {
        let name_ok = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        if !name_ok || value.contains(['\r', '\n']) {
            return Err(AppError::field("headers", "invalid HTTP header"));
        }
    }
    Ok(())
}

fn provider(state: &AppState, kind: &str) -> AppResult<Arc<dyn SourceProvider>> {
    state
        .extensions()
        .source(kind)
        .cloned()
        .ok_or_else(|| AppError::Unavailable(format!("source type {kind} is not available")))
}

fn transformed(
    state: &AppState,
    provider: &Arc<dyn SourceProvider>,
    transform_id: &str,
    config: Value,
) -> AppResult<TransformedSource> {
    let t = state
        .extensions()
        .transform(transform_id)
        .cloned()
        .ok_or_else(|| AppError::field("transform_id", "unknown transform"))?;
    Ok(TransformedSource::new(
        Arc::clone(provider),
        t,
        TransformConfig(config),
        Arc::clone(state.head_cache()),
    ))
}

/// Chooses the transformation: manual choice, otherwise rules by location and automatic detection.
async fn select(
    state: &AppState,
    provider: Arc<dyn SourceProvider>,
    stored: StoredSource,
    info: SourceInfo,
    location: SourceLocation<'_>,
    manual: Option<ManualTransform>,
) -> AppResult<Prepared> {
    if let Some(m) = manual {
        let transform = transformed(state, &provider, &m.transform_id, m.config.clone())?;
        return Ok(Prepared {
            source: Arc::new(ResolvedSource {
                provider,
                stored,
                transform: Some(transform),
            }),
            info,
            transform_id: Some(m.transform_id),
            rule_id: None,
            manual_config: Some(m.config),
        });
    }
    let rows = db_transforms::list(state.db()).await?;
    let rules: Vec<Rule> = rows.iter().filter_map(rule_from_row).collect();
    // detection only for rules with auto_detect (reads the start of the source)
    let mut detected = Vec::new();
    for rule in rules.iter().filter(|r| r.enabled && r.auto_detect) {
        if let Some(t) = state.extensions().transform(&rule.transform_id)
            && TransformedSource::detects(t.as_ref(), provider.as_ref(), &stored).await
        {
            detected.push(rule.transform_id.clone());
        }
    }
    let choice = choose(None, &rules, &location, |id| {
        detected.iter().any(|d| d == id)
    });
    let (transform, transform_id, rule_id) = match choice {
        Choice::Rule {
            rule_id,
            transform_id,
        } => {
            let row = rows
                .iter()
                .find(|r| r.id == rule_id)
                .expect("chosen rule exists");
            let config = decrypt_config(state.secrets().current().keyring(), &row.config)?;
            (
                Some(transformed(state, &provider, &transform_id, config)?),
                Some(transform_id),
                Some(rule_id),
            )
        }
        _ => (None, None, None),
    };
    Ok(Prepared {
        source: Arc::new(ResolvedSource {
            provider,
            stored,
            transform,
        }),
        info,
        transform_id,
        rule_id,
        manual_config: None,
    })
}

fn stored(kind: &str, config: Value, info: &SourceInfo) -> StoredSource {
    StoredSource {
        // temporary ID for the header cache; the stored file gets its own
        media_file_id: Uuid::now_v7(),
        kind: kind.into(),
        config,
        size: info.size,
        etag: Some(info.etag.clone().unwrap_or_else(|| {
            format!(
                "{}:{}",
                info.size.unwrap_or_default(),
                info.modified_at.unwrap_or_default()
            )
        })),
    }
}

/// An empty file (typically an unfinished download) makes no sense to send to ffprobe.
fn check_not_empty(field: &str, info: &SourceInfo) -> AppResult<()> {
    if info.size == Some(0) {
        return Err(AppError::field(
            field,
            "file is empty (0 bytes), probably an unfinished download",
        ));
    }
    Ok(())
}

/// Local file in a root with the chosen transformation.
pub async fn prepare_local(
    state: &AppState,
    root: &RootRow,
    rel_path: &str,
    manual: Option<ManualTransform>,
) -> AppResult<Prepared> {
    if !root.active {
        return Err(AppError::field("root_id", "storage root is deactivated"));
    }
    let provider = provider(state, LOCAL)?;
    let config = local_config(root, rel_path);
    let spec = SourceSpec {
        kind: LOCAL.into(),
        config: config.clone(),
    };
    let info = with_timeout(SOURCE_TIMEOUT, provider.validate(&spec))
        .await
        .map_err(|e| ext_error("rel_path", e))?;
    check_not_empty("rel_path", &info)?;
    let stored = stored(LOCAL, config, &info);
    select(
        state,
        provider,
        stored,
        info,
        SourceLocation::Root(root.id),
        manual,
    )
    .await
}

/// Direct HTTP link with the chosen transformation (rules by domain).
pub async fn prepare_http(
    state: &AppState,
    url: &str,
    headers: &BTreeMap<String, String>,
    manual: Option<ManualTransform>,
) -> AppResult<Prepared> {
    check_headers(headers)?;
    let provider = provider(state, HTTP)?;
    let config = http_config(url, headers);
    let spec = SourceSpec {
        kind: HTTP.into(),
        config: config.clone(),
    };
    let info = with_timeout(SOURCE_TIMEOUT, provider.validate(&spec))
        .await
        .map_err(|e| ext_error("url", e))?;
    check_not_empty("url", &info)?;
    let stored = stored(HTTP, config, &info);
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    select(
        state,
        provider,
        stored,
        info,
        SourceLocation::HttpHost(&host),
        manual,
    )
    .await
}

/// A file from a service (`link`): a direct link from the extension by the account `user`, then as an HTTP link.
/// Also returns the resolved link (reference to store, file name, page in the service).
pub async fn prepare_link(
    state: &AppState,
    source: &str,
    user: Option<Uuid>,
    input: &Value,
    manual: Option<ManualTransform>,
) -> AppResult<(Prepared, ResolvedLink)> {
    let link = links::resolve(state, source, user, input).await?;
    let mut prepared = prepare_http(state, &link.url, &link.headers, manual).await?;
    if link.file_name.is_some() {
        prepared.info.file_name.clone_from(&link.file_name);
    }
    Ok((prepared, link))
}

/// Stored library file (re-analysis, stream). The transformation and its configuration
/// are taken from `media_files` (per file), or from the rule it comes from.
pub async fn resolve_file(state: &AppState, file: &FileRow) -> AppResult<Arc<ResolvedSource>> {
    resolve_file_as(state, file, None).await
}

/// Stored file for a specific user: a source from a service (`link`) is opened by a direct
/// link created by their account (`None` = background job, any account).
pub async fn resolve_file_as(
    state: &AppState,
    file: &FileRow,
    user: Option<Uuid>,
) -> AppResult<Arc<ResolvedSource>> {
    let keyring = state.secrets().current().keyring().clone();
    // a source from a service keeps behaving as a direct HTTP link
    let kind = if file.source_kind == links::LINK {
        HTTP
    } else {
        file.source_kind.as_str()
    };
    let config = match file.source_kind.as_str() {
        links::LINK => {
            let link = links::resolve_file(state, file, user).await?;
            http_config(&link.url, &link.headers)
        }
        LOCAL => {
            let root_id = file.root_id.ok_or(AppError::NotFound)?;
            let root = roots::get(state.db(), root_id)
                .await?
                .ok_or(AppError::NotFound)?;
            local_config(&root, file.rel_path.as_deref().unwrap_or_default())
        }
        HTTP => {
            let headers = decrypt_headers(&keyring, file.http_headers.as_deref())?;
            http_config(file.url.as_deref().unwrap_or_default(), &headers)
        }
        _ => file
            .source_config
            .as_ref()
            .map(|c| c.0.clone())
            .unwrap_or_default(),
    };
    let provider = provider(state, kind)?;
    let transform = match &file.transform_id {
        None => None,
        Some(id) => {
            let config = match (&file.transform_config, file.transform_rule_id) {
                (Some(c), _) => decrypt_config(&keyring, c)?,
                (None, Some(rule_id)) => {
                    let rule = db_transforms::get(state.db(), rule_id)
                        .await?
                        .ok_or_else(|| {
                            AppError::Unavailable("transform rule has been deleted".into())
                        })?;
                    decrypt_config(&keyring, &rule.config)?
                }
                (None, None) => {
                    return Err(AppError::Unavailable("missing transform config".into()));
                }
            };
            Some(transformed(state, &provider, id, config)?)
        }
    };
    let stored = StoredSource {
        media_file_id: file.id,
        kind: kind.to_owned(),
        config,
        size: file.size.map(|s| s as u64),
        etag: file.etag.clone().or_else(|| {
            file.mtime
                .map(|m| format!("{}:{}", file.size.unwrap_or_default(), m.unix_timestamp()))
        }),
    };
    Ok(Arc::new(ResolvedSource {
        provider,
        stored,
        transform,
    }))
}

/// Verifies the source again (current size, ETag) and returns fresh information.
pub async fn revalidate(source: &ResolvedSource) -> AppResult<SourceInfo> {
    let spec = SourceSpec {
        kind: source.stored.kind.clone(),
        config: source.stored.config.clone(),
    };
    with_timeout(SOURCE_TIMEOUT, source.provider.validate(&spec))
        .await
        .map_err(|e| ext_error("source", e))
}

/// Full file path on the server (storage folder + path in it) for the administrator: to copy,
/// open in a file manager. Separators according to the server's system.
pub fn full_path(mount_path: &str, rel_path: &str) -> String {
    rel_path
        .split('/')
        .filter(|s| !s.is_empty())
        .fold(std::path::PathBuf::from(mount_path), |p, s| p.join(s))
        .to_string_lossy()
        .into_owned()
}
