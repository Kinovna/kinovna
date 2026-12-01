//! Optional root watcher (server specification 5.17, `notify`, per-root `watch_enabled`):
//! - a new video is queued in the findings queue once its size stabilizes (`media.watch_stable_seconds`, copying finished),
//!   a moved library file gets a relink suggestion;
//! - subtitles and audio next to the video are attached or detached immediately (`services::external`);
//! - a video deleted from the library is marked `missing`, a deleted finding disappears from the queue.
//!
//! On network disks events may not arrive; the scheduled scan still serves there.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use kinovna_db::files as db_files;
use kinovna_db::pending;
use kinovna_db::roots::{self, RootRow};
use kinovna_domain::paths::to_rel_path;
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::source::SourceStatus;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use time::OffsetDateTime;
use tokio::sync::mpsc;
use tokio::time::Instant;
use uuid::Uuid;

use crate::routes::admin_sources::codec_for;
use crate::services::auto_import::AutoImport;
use crate::services::scan::{self, Suggestions, is_video};
use crate::services::{external, moves};
use crate::state::AppState;

/// How often to check that the size of new videos has stabilized.
const TICK: Duration = Duration::from_secs(2);

/// A change on disk from `notify`.
#[derive(Debug)]
struct Change {
    root_id: Uuid,
    path: PathBuf,
    removed: bool,
}

struct RootWatch {
    _watcher: RecommendedWatcher,
}

/// Running root watchers.
#[derive(Default)]
pub struct Watchers {
    roots: Mutex<HashMap<Uuid, RootWatch>>,
    tx: OnceLock<mpsc::UnboundedSender<Change>>,
}

impl Watchers {
    /// Watched roots (for the overview and tests).
    pub fn watched(&self) -> Vec<Uuid> {
        self.roots
            .lock()
            .expect("watchers")
            .keys()
            .copied()
            .collect()
    }
}

/// Starts change processing and watchers for roots with `watch_enabled`.
pub fn start(state: &AppState) {
    let (tx, rx) = mpsc::unbounded_channel();
    if state.watchers().tx.set(tx).is_err() {
        return;
    }
    tokio::spawn(process(state.clone(), rx));
    let state = state.clone();
    tokio::spawn(async move { reload(&state).await });
}

/// After roots change: adds watchers to newly enabled ones, stops disabled and deleted ones.
pub async fn reload(state: &AppState) {
    let Some(tx) = state.watchers().tx.get().cloned() else {
        return;
    };
    let wanted: Vec<RootRow> = match roots::list(state.db()).await {
        Ok(list) => list
            .into_iter()
            .filter(|r| r.active && r.watch_enabled)
            .collect(),
        Err(err) => {
            tracing::warn!(error = %err, "watcher: cannot load storage roots");
            return;
        }
    };
    let mut running = state.watchers().roots.lock().expect("watchers");
    let ids: HashSet<Uuid> = wanted.iter().map(|r| r.id).collect();
    running.retain(|id, _| ids.contains(id));
    for root in wanted {
        if running.contains_key(&root.id) {
            continue;
        }
        match watch_root(&root, tx.clone()) {
            Ok(w) => {
                tracing::info!(root = %root.id, path = %root.mount_path, "watching storage root");
                running.insert(root.id, w);
            }
            Err(err) => {
                tracing::warn!(root = %root.id, error = %err, "cannot watch storage root");
            }
        }
    }
}

fn watch_root(root: &RootRow, tx: mpsc::UnboundedSender<Change>) -> notify::Result<RootWatch> {
    let root_id = root.id;
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
        let Ok(event) = res else {
            return;
        };
        let removed = match event.kind {
            EventKind::Remove(_) => true,
            EventKind::Create(_) | EventKind::Modify(_) => false,
            _ => return,
        };
        for path in event.paths {
            // a rename reports both the old and the new path; processing decides by existence
            let _ = tx.send(Change {
                root_id,
                removed: removed || !path.exists(),
                path,
            });
        }
    })?;
    watcher.watch(Path::new(&root.mount_path), RecursiveMode::Recursive)?;
    Ok(RootWatch { _watcher: watcher })
}

/// A new video waiting for its size to stabilize.
struct Growing {
    root_id: Uuid,
    size: u64,
    since: Instant,
}

async fn process(state: AppState, mut rx: mpsc::UnboundedReceiver<Change>) {
    let mut growing: HashMap<PathBuf, Growing> = HashMap::new();
    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            change = rx.recv() => {
                let Some(change) = change else { return };
                if let Err(err) = on_change(&state, change, &mut growing).await {
                    tracing::warn!(error = %err, "watcher: change not processed");
                }
            }
            _ = tick.tick() => {
                if growing.is_empty() {
                    continue;
                }
                let stable = Duration::from_secs(
                    state.settings().snapshot().int(keys::WATCH_STABLE_SECONDS).max(1) as u64,
                );
                let ready = settle(&mut growing, stable);
                for (path, root_id) in ready {
                    if let Err(err) = queue_video(&state, root_id, &path).await {
                        tracing::warn!(path = %path.display(), error = %err, "watcher: file not queued");
                    }
                }
            }
        }
    }
}

/// Videos whose size has not changed for `stable` (others are updated).
fn settle(growing: &mut HashMap<PathBuf, Growing>, stable: Duration) -> Vec<(PathBuf, Uuid)> {
    let mut ready = Vec::new();
    growing.retain(|path, g| {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if meta.len() != g.size {
            g.size = meta.len();
            g.since = Instant::now();
            return true;
        }
        if g.since.elapsed() >= stable && g.size > 0 {
            ready.push((path.clone(), g.root_id));
            return false;
        }
        true
    });
    ready
}

async fn root_and_rel(
    state: &AppState,
    root_id: Uuid,
    path: &Path,
) -> crate::error::AppResult<Option<(RootRow, String)>> {
    let Some(root) = roots::get(state.db(), root_id).await? else {
        return Ok(None);
    };
    let Ok(canonical_root) = Path::new(&root.mount_path).canonicalize() else {
        return Ok(None);
    };
    // a deleted file can no longer be canonicalized, its folder is enough
    let absolute = match (
        path.parent().and_then(|p| p.canonicalize().ok()),
        path.file_name(),
    ) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => return Ok(None),
    };
    Ok(to_rel_path(&canonical_root, &absolute).map(|rel| (root, rel)))
}

async fn on_change(
    state: &AppState,
    change: Change,
    growing: &mut HashMap<PathBuf, Growing>,
) -> crate::error::AppResult<()> {
    let name = change
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_owned();
    let video = is_video(&name);
    let track = codec_for(&name).is_some();
    if !video && !track {
        return Ok(());
    }
    let Some((root, rel)) = root_and_rel(state, change.root_id, &change.path).await? else {
        return Ok(());
    };
    // system and excluded folders (Temp, #recycle…) are not watched
    if kinovna_domain::paths::is_excluded(&rel, &root.excluded_paths) {
        return Ok(());
    }
    if track {
        return sync_neighbours(state, &root, &rel).await;
    }
    if change.removed {
        growing.remove(&change.path);
        return video_removed(state, &root, &rel).await;
    }
    let size = std::fs::metadata(&change.path)
        .map(|m| m.len())
        .unwrap_or(0);
    growing
        .entry(change.path)
        .and_modify(|g| {
            if g.size != size {
                g.size = size;
                g.since = Instant::now();
            }
        })
        .or_insert(Growing {
            root_id: root.id,
            size,
            since: Instant::now(),
        });
    Ok(())
}

/// Subtitles or audio appeared or disappeared: synchronizes videos in the same folder whose name
/// is the start of the file name.
async fn sync_neighbours(
    state: &AppState,
    root: &RootRow,
    rel: &str,
) -> crate::error::AppResult<()> {
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    for file in db_files::local_in_dir(state.db(), root.id, dir).await? {
        let stem = file
            .rel_path
            .as_deref()
            .and_then(|p| p.rsplit('/').next())
            .and_then(|n| n.rsplit_once('.').map(|(s, _)| s.to_owned()));
        if stem.is_some_and(|s| name.starts_with(&s)) {
            let synced = external::sync_file(state, &file).await?;
            if synced.added + synced.removed > 0 {
                state.events().publish(
                    None,
                    EventPayload::ItemUpdated {
                        item_id: file.media_item_id,
                    },
                );
            }
        }
    }
    Ok(())
}

async fn video_removed(state: &AppState, root: &RootRow, rel: &str) -> crate::error::AppResult<()> {
    pending::delete_path(state.db(), root.id, rel).await?;
    let Some(file) = db_files::at_location(state.db(), root.id, rel).await? else {
        return Ok(());
    };
    if file.status == "missing" {
        return Ok(());
    }
    let failed = db_files::failed_checks(state.db(), file.id).await? + 1;
    db_files::set_check_result(
        state.db(),
        file.id,
        "missing",
        failed,
        OffsetDateTime::now_utc(),
    )
    .await?;
    tracing::info!(file = %file.id, path = rel, "library file removed from disk");
    state.events().publish(
        None,
        EventPayload::FileStatusChanged {
            file_id: file.id,
            status: SourceStatus::Missing,
        },
    );
    // a move = a deletion + a new file; the new file may have arrived first
    moves::suggest_for_missing(state, &file).await
}

async fn queue_video(state: &AppState, root_id: Uuid, path: &Path) -> crate::error::AppResult<()> {
    let Some((root, rel)) = root_and_rel(state, root_id, path).await? else {
        return Ok(());
    };
    if db_files::at_location(state.db(), root.id, &rel)
        .await?
        .is_some()
        || pending::exists(state.db(), root.id, &rel).await?
    {
        return Ok(());
    }
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        return Ok(());
    }
    let handled = scan::handle_found(
        state,
        &root,
        &rel,
        size,
        &mut Suggestions::default(),
        &mut AutoImport::default(),
    )
    .await?;
    let scan::Handled::Queued {
        pending_id,
        moved_file_id,
    } = handled
    else {
        // a clear file (the next episode of a library series) goes straight into the library
        return Ok(());
    };
    tracing::info!(root = %root.id, path = %rel, "watcher: new file queued");
    // a moved library file is not news
    if moved_file_id.is_none() {
        scan::notify_found(state, &root, 1, Some(&rel));
    }
    state.events().publish(
        None,
        EventPayload::PendingAdded {
            pending_id,
            root_id: root.id,
            moved_file_id,
        },
    );
    Ok(())
}
