//! Optional root scan (server specification 5.5.5, 5.17): finds video files that are not yet
//! in the library and puts them into the `pending_files` queue with the parser result and a TMDB suggestion.
//! It never adds anything to the library; the admin does that through the same analyze/commit flow.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use kinovna_db::files as db_files;
use kinovna_db::pending::{self, NewPending};
use kinovna_db::roots::{self, RootRow};
use kinovna_domain::paths::{resolve_in_root, to_rel_path};
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::types::ItemKind;
use serde::Serialize;
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::routes::admin_items::{source_candidates, tmdb_candidates};
use crate::routes::admin_roots::VIDEO_EXTENSIONS;
use crate::services::auto_import::AutoImport;
use crate::services::moves;
use crate::state::AppState;

/// Max. directory depth when scanning a whole root.
const SCAN_DEPTH: usize = 12;
/// Safeguard against endless traversal of huge disks.
const MAX_FILES: usize = 100_000;

pub fn is_video(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| VIDEO_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// Video file found during traversal.
pub struct Found {
    pub rel_path: String,
    pub size: u64,
}

/// Recursively walks `start` (inside the root `canonical_root`) and returns video files.
/// Hidden items and symlinks outside the root are skipped (server specification 5.4).
/// Video files under `start` (down to depth `max_depth`). Skips system folders and folders
/// from `excluded` (paths relative to the root, a root setting).
pub fn walk_videos(
    canonical_root: &Path,
    start: &Path,
    max_depth: usize,
    excluded: &[String],
) -> Vec<Found> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(start.to_owned(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if kinovna_domain::paths::is_system_name(&name) {
                continue;
            }
            let Ok(target) = entry.path().canonicalize() else {
                continue;
            };
            if !target.starts_with(canonical_root) {
                continue;
            }
            if target.is_dir() {
                let excluded_dir = !excluded.is_empty()
                    && to_rel_path(canonical_root, &dir.join(&name))
                        .is_some_and(|rel| kinovna_domain::paths::is_excluded(&rel, excluded));
                if depth < max_depth && !excluded_dir {
                    stack.push((dir.join(&name), depth + 1));
                }
            } else if is_video(&name)
                && let Some(rel_path) = to_rel_path(canonical_root, &dir.join(&name))
            {
                let size = target.metadata().map_or(0, |m| m.len());
                out.push(Found { rel_path, size });
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

// ---------- scan state ----------

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ScanStatus {
    pub root_id: Uuid,
    pub running: bool,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub finished_at: Option<OffsetDateTime>,
    /// Video files in the root.
    pub found: u32,
    /// New findings in the queue.
    pub added: u32,
    /// Clear findings added straight to the library (episodes and title versions that are already in it).
    pub imported: u32,
    /// Removed findings (the file disappeared or is already in the library).
    pub removed: u32,
    pub error: Option<String>,
}

/// Last scan of each root (in memory, forgotten after a restart).
#[derive(Default)]
pub struct Scans(Mutex<HashMap<Uuid, ScanStatus>>);

impl Scans {
    pub fn get(&self, root_id: Uuid) -> Option<ScanStatus> {
        self.0.lock().expect("scans lock").get(&root_id).cloned()
    }

    /// Registers a new run; `None` if the root is already being scanned.
    fn begin(&self, root_id: Uuid) -> Option<ScanStatus> {
        let mut map = self.0.lock().expect("scans lock");
        if map.get(&root_id).is_some_and(|s| s.running) {
            return None;
        }
        let status = ScanStatus {
            root_id,
            running: true,
            started_at: OffsetDateTime::now_utc(),
            finished_at: None,
            found: 0,
            added: 0,
            imported: 0,
            removed: 0,
            error: None,
        };
        map.insert(root_id, status.clone());
        Some(status)
    }

    fn finish(&self, root_id: Uuid, result: Result<Counts, String>) {
        let mut map = self.0.lock().expect("scans lock");
        if let Some(s) = map.get_mut(&root_id) {
            s.running = false;
            s.finished_at = Some(OffsetDateTime::now_utc());
            match result {
                Ok(c) => {
                    s.found = c.found;
                    s.added = c.added;
                    s.imported = c.imported;
                    s.removed = c.removed;
                }
                Err(e) => s.error = Some(e),
            }
        }
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct Counts {
    found: u32,
    added: u32,
    imported: u32,
    removed: u32,
}

/// Starts a root scan in the background. A root that is already being scanned returns `409`.
pub fn start(state: &AppState, root: RootRow) -> AppResult<ScanStatus> {
    let status = begin(state, &root)?;
    let state = state.clone();
    tokio::spawn(async move {
        let _ = finish(&state, &root).await;
    });
    Ok(status)
}

/// Root scan waiting for the result (a scheduled job).
pub async fn scan_and_wait(state: &AppState, root: RootRow) -> AppResult<ScanStatus> {
    begin(state, &root)?;
    finish(state, &root).await
}

fn begin(state: &AppState, root: &RootRow) -> AppResult<ScanStatus> {
    if !root.active {
        return Err(AppError::Conflict("storage root is inactive".into()));
    }
    state
        .scans()
        .begin(root.id)
        .ok_or_else(|| AppError::Conflict("scan is already running".into()))
}

async fn finish(state: &AppState, root: &RootRow) -> AppResult<ScanStatus> {
    let root_id = root.id;
    let result = run(state, root).await;
    match &result {
        Ok(c) => {
            tracing::info!(%root_id, found = c.found, added = c.added, imported = c.imported, removed = c.removed, "scan finished");
            notify_found(state, root, c.added, None);
            state.events().publish(
                None,
                EventPayload::ScanFinished {
                    root_id,
                    added: c.added,
                },
            );
        }
        Err(e) => tracing::warn!(%root_id, error = %e, "scan failed"),
    }
    let error = result.as_ref().err().map(|e| e.to_string());
    state
        .scans()
        .finish(root_id, result.map_err(|e| e.to_string()));
    match error {
        Some(e) => Err(AppError::Unavailable(e)),
        None => state.scans().get(root_id).ok_or(AppError::NotFound),
    }
}

async fn run(state: &AppState, root: &RootRow) -> AppResult<Counts> {
    let mount = PathBuf::from(&root.mount_path);
    let excluded = root.excluded_paths.0.clone();
    let found = tokio::task::spawn_blocking(move || {
        let canonical = mount.canonicalize()?;
        Ok::<_, std::io::Error>(walk_videos(&canonical, &canonical, SCAN_DEPTH, &excluded))
    })
    .await
    .map_err(|e| AppError::Unavailable(e.to_string()))?
    .map_err(|_| AppError::Unavailable("storage root is not readable".into()))?;
    // do not offer empty files (unfinished downloads); the next scan finds them once complete
    let found: Vec<Found> = found.into_iter().filter(|f| f.size > 0).collect();

    let in_library: HashSet<String> = roots::library_paths_under(state.db(), root.id, "")
        .await?
        .into_iter()
        .collect();
    let queued = pending::paths_of_root(state.db(), root.id).await?;
    let queued_by_path: HashMap<&str, &pending::QueuedPath> =
        queued.iter().map(|q| (q.rel_path.as_str(), q)).collect();
    let present: HashSet<&str> = found.iter().map(|f| f.rel_path.as_str()).collect();

    // findings that disappeared from disk or have meanwhile been added to the library
    let stale: Vec<Uuid> = queued
        .iter()
        .filter(|q| !present.contains(q.rel_path.as_str()) || in_library.contains(&q.rel_path))
        .map(|q| q.id)
        .collect();
    pending::delete_ids(state.db(), &stale).await?;

    let mut suggestions = Suggestions::default();
    let mut auto = AutoImport::default();
    let (mut added, mut imported) = (0u32, 0u32);
    for file in found.iter().filter(|f| !in_library.contains(&f.rel_path)) {
        match queued_by_path.get(file.rel_path.as_str()) {
            // a rejected or moved library file (relink suggestion) stays as it is
            Some(q) if q.dismissed || q.moved_file_id.is_some() => {}
            // a finding from before: a clear one is now added automatically and disappears from the queue
            Some(q) => {
                if auto.try_add(state, root, &file.rel_path).await {
                    pending::delete_ids(state.db(), &[q.id]).await?;
                    imported += 1;
                }
            }
            None => {
                let handled = handle_found(
                    state,
                    root,
                    &file.rel_path,
                    file.size,
                    &mut suggestions,
                    &mut auto,
                )
                .await?;
                match handled {
                    Handled::Imported => imported += 1,
                    Handled::Queued { .. } => added += 1,
                }
            }
        }
    }
    Ok(Counts {
        found: found.len() as u32,
        added,
        imported,
        removed: stale.len() as u32,
    })
}

/// Notification about new files in Found to everyone with the permission `library.notify_pending`
/// (summarized after a scan, for a single file from folder watching). Text in the server's default language.
pub fn notify_found(state: &AppState, root: &RootRow, added: u32, file: Option<&str>) {
    if added == 0 {
        return;
    }
    let lang = crate::services::i18n::default_language(state);
    let name = file.map(|f| f.rsplit('/').next().unwrap_or(f).to_owned());
    let title = match (lang.as_str(), &name) {
        ("cs", Some(_)) => "Nový soubor v Nalezených".to_owned(),
        ("cs", None) => format!("Nové soubory v Nalezených: {added}"),
        ("sk", Some(_)) => "Nový súbor v Nájdených".to_owned(),
        ("sk", None) => format!("Nové súbory v Nájdených: {added}"),
        (_, Some(_)) => "New file in Found files".to_owned(),
        (_, None) => format!("New files in Found files: {added}"),
    };
    let body = match (lang.as_str(), name) {
        (_, Some(name)) => format!("{name} ({})", root.name),
        ("cs", None) => format!("Úložiště {}", root.name),
        ("sk", None) => format!("Úložisko {}", root.name),
        (_, None) => format!("Storage {}", root.name),
    };
    let state = state.clone();
    let link = format!("/admin/pending?root={}", root.id);
    tokio::spawn(async move {
        let notify = kinovna_extensions::notify::Notify {
            users: Vec::new(),
            permission: Some(kinovna_domain::permissions::keys::LIBRARY_NOTIFY_PENDING.to_owned()),
            except: Vec::new(),
            title,
            body: Some(body),
            link: Some(link),
        };
        if let Err(err) = crate::services::notifications::send(&state, "core", notify).await {
            tracing::warn!(error = %err, "found files notification failed");
        }
    });
}

/// What happened to a new finding.
pub enum Handled {
    /// A clear file straight into the library.
    Imported,
    /// In the approval queue (`moved_file_id` = the moved library file).
    Queued {
        pending_id: Uuid,
        moved_file_id: Option<Uuid>,
    },
}

/// New file (scan and folder watching): a moved library file goes to the queue with a relink
/// suggestion, a clear file straight into the library, others to the approval queue.
pub async fn handle_found(
    state: &AppState,
    root: &RootRow,
    rel_path: &str,
    size: u64,
    suggestions: &mut Suggestions,
    auto: &mut AutoImport,
) -> AppResult<Handled> {
    let moved_file_id = match resolve_in_root(Path::new(&root.mount_path), rel_path) {
        Ok(path) => moves::moved_from(state, &path, size).await?,
        Err(_) => None,
    };
    if moved_file_id.is_none() && auto.try_add(state, root, rel_path).await {
        return Ok(Handled::Imported);
    }
    let pending_id = queue_found(state, root, rel_path, size, moved_file_id, suggestions).await?;
    Ok(Handled::Queued {
        pending_id,
        moved_file_id,
    })
}

/// Puts a new file into the queue: the parser result, a TMDB suggestion and a relink suggestion if it is
/// a moved library file (`moved_file_id`). Returns the finding ID.
async fn queue_found(
    state: &AppState,
    root: &RootRow,
    rel_path: &str,
    size: u64,
    moved_file_id: Option<Uuid>,
    suggestions: &mut Suggestions,
) -> AppResult<Uuid> {
    // a moved file already has a title, it does not need a TMDB suggestion
    let parsed = state.extensions().parse_name(rel_path).await;
    let suggestion = match (&parsed, moved_file_id) {
        (Some(p), None) => suggestions.lookup(state, p).await,
        _ => None,
    };
    let parsed = parsed.map(|p| serde_json::to_value(p).expect("parsed name serializes"));
    let id = Uuid::now_v7();
    pending::insert(
        state.db(),
        &NewPending {
            id,
            root_id: root.id,
            rel_path,
            size: size as i64,
            detected_at: OffsetDateTime::now_utc(),
            parsed: parsed.as_ref(),
            suggested_tmdb: suggestion.as_ref(),
            moved_file_id,
        },
    )
    .await?;
    if let Some(file) = moved_file_id {
        tracing::info!(%file, to = rel_path, "moved file detected");
    }
    Ok(id)
}

/// TMDB suggestions, one query per title (a whole season = one query).
#[derive(Default)]
pub struct Suggestions {
    cache: HashMap<(bool, String, Option<u16>), Option<Value>>,
    /// TMDB errors in a row; after three the rest of the run goes without suggestions (TMDB not set up or
    /// unavailable), one missed response is not enough.
    failures: u32,
}

impl Suggestions {
    pub(crate) async fn lookup(
        &mut self,
        state: &AppState,
        parsed: &kinovna_extensions::parser::ParsedName,
    ) -> Option<Value> {
        if self.failures >= 3 || parsed.title.trim().is_empty() {
            return None;
        }
        let series = parsed.kind_hint == Some(ItemKind::Episode) || parsed.season.is_some();
        // for series the year in the file name is often missing or belongs to the episode
        let year = if series { None } else { parsed.year };
        let key = (series, parsed.title.to_lowercase(), year);
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }
        let kind = if series {
            ItemKind::Series
        } else {
            ItemKind::Movie
        };
        let mut result = match tmdb_candidates(state, &parsed.title, kind, year).await {
            Ok(list) => {
                self.failures = 0;
                list.into_iter()
                    .next()
                    .map(|c| serde_json::to_value(c).expect("candidate serializes"))
            }
            Err(e) => {
                tracing::debug!(error = %e, "scan: TMDB suggestion failed");
                self.failures += 1;
                // an outage is not "no match": do not remember it, it will be tried with the next file
                return None;
            }
        };
        // TMDB does not know the title: a suggestion from another source (IMDb from a plugin)
        if result.is_none() {
            for provider in state.extensions().metadata_providers() {
                if provider.id() == crate::services::library::TMDB
                    || !provider.supports().contains(&kind)
                {
                    continue;
                }
                if let Ok(list) =
                    source_candidates(state, provider.id(), &parsed.title, kind, year).await
                    && let Some(c) = list.into_iter().next()
                {
                    result = Some(serde_json::to_value(c).expect("candidate serializes"));
                    break;
                }
            }
        }
        self.cache.insert(key, result.clone());
        result
    }
}

/// Result of re-identifying the queue.
#[derive(Debug, Default, Clone, Copy, Serialize, ToSchema)]
pub struct ReidentifyCounts {
    /// Findings added straight to the library.
    pub imported: u32,
    /// Findings that got a title suggestion.
    pub suggested: u32,
    /// Findings that stayed in the queue.
    pub remaining: u32,
}

/// Re-identifies the Found files queue (the `identify_found` job, without scanning disks):
/// adds clear findings (TMDB, then other sources), fills in a suggestion for the others. `progress(done, total)`.
pub async fn reidentify(
    state: &AppState,
    progress: impl Fn(usize, usize),
) -> AppResult<ReidentifyCounts> {
    let roots: HashMap<Uuid, RootRow> = roots::list(state.db())
        .await?
        .into_iter()
        .filter(|r| r.active)
        .map(|r| (r.id, r))
        .collect();
    let rows = pending::list(state.db(), None, false).await?;
    let mut auto = AutoImport::default();
    let mut suggestions = Suggestions::default();
    let mut counts = ReidentifyCounts::default();
    let rows: Vec<_> = rows
        .into_iter()
        .filter(|r| r.moved_file_id.is_none())
        .collect();
    let total = rows.len();
    for (i, row) in rows.into_iter().enumerate() {
        progress(i, total);
        let Some(root) = roots.get(&row.root_id) else {
            continue;
        };
        // the file has meanwhile been added to the library (sync, manual addition): the finding is unnecessary
        if db_files::find_local(state.db(), root.id, &row.rel_path)
            .await?
            .is_some()
        {
            pending::delete_ids(state.db(), &[row.id]).await?;
            continue;
        }
        if auto.try_add(state, root, &row.rel_path).await {
            pending::delete_ids(state.db(), &[row.id]).await?;
            counts.imported += 1;
            continue;
        }
        counts.remaining += 1;
        if row.suggested_tmdb.is_none()
            && let Some(parsed) = state.extensions().parse_name(&row.rel_path).await
            && let Some(suggestion) = suggestions.lookup(state, &parsed).await
        {
            pending::set_suggestion(state.db(), row.id, &suggestion).await?;
            counts.suggested += 1;
        }
    }
    progress(total, total);
    Ok(counts)
}
