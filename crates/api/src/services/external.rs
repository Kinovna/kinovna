//! External tracks from the library: subtitles and audio with the same base name next to the file are attached
//! automatically (like in Jellyfin) and deleted files are detached. Downloaded and uploaded subtitles are stored
//! next to the video, so they are detached too when the file disappears; generated tracks in `data_dir` are
//! not synchronized.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use kinovna_db::files::{self as db_files, ExternalTrackRow, FileRow};
use kinovna_db::roots;
use uuid::Uuid;

use crate::error::AppResult;
use crate::routes::admin_sources::{ExternalCandidate, find_external};
use crate::services::subtitles::external_path;
use crate::state::AppState;

/// Result of synchronizing one file.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Synced {
    pub added: usize,
    pub removed: usize,
}

impl std::ops::AddAssign for Synced {
    fn add_assign(&mut self, other: Self) {
        self.added += other.added;
        self.removed += other.removed;
    }
}

fn row(file_id: Uuid, c: ExternalCandidate) -> ExternalTrackRow {
    ExternalTrackRow {
        id: Uuid::now_v7(),
        media_file_id: file_id,
        kind: c.kind,
        source: "library".into(),
        provider: None,
        root_id: Some(c.root_id),
        path: c.rel_path,
        codec: c.codec,
        language: c.language,
        title: None,
        is_forced: c.is_forced,
        derived_from_stream: None,
    }
}

/// Per-file lock: the item detail, playback and the watcher can synchronize concurrently.
fn lock_for(file_id: Uuid) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<Uuid, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .expect("sync locks");
    locks.retain(|_, l| Arc::strong_count(l) > 1);
    Arc::clone(locks.entry(file_id).or_default())
}

/// Attaches new files next to the video and detaches those that disappeared from the library. Files outside
/// the library (HTTP) and an unavailable root are skipped.
pub async fn sync_file(state: &AppState, file: &FileRow) -> AppResult<Synced> {
    let lock = lock_for(file.id);
    let _guard = lock.lock().await;
    let (Some(root_id), Some(rel_path)) = (file.root_id, file.rel_path.as_deref()) else {
        return Ok(Synced::default());
    };
    let Some(root) = roots::get(state.db(), root_id).await? else {
        return Ok(Synced::default());
    };
    // an unmounted disk must not detach all subtitles
    if !std::path::Path::new(&root.mount_path).is_dir() {
        return Ok(Synced::default());
    }
    let attached = db_files::external_tracks(state.db(), &[file.id]).await?;
    let mut synced = Synced::default();
    // files in the root (from the library and subtitles stored next to the video) that disappeared
    for track in attached.iter().filter(|t| t.root_id.is_some()) {
        let exists = match external_path(state, track).await {
            Ok(path) => tokio::fs::try_exists(&path).await.unwrap_or(true),
            Err(_) => false,
        };
        if !exists && db_files::delete_external_track(state.db(), track.id).await? {
            synced.removed += 1;
        }
    }
    let root_for_scan = root.clone();
    let rel = rel_path.to_owned();
    let found = tokio::task::spawn_blocking(move || find_external(&root_for_scan, &rel))
        .await
        .unwrap_or_default();
    for candidate in found {
        let known = attached
            .iter()
            .any(|t| t.root_id == Some(candidate.root_id) && t.path == candidate.rel_path);
        if !known {
            db_files::insert_external_track(state.db(), &row(file.id, candidate)).await?;
            synced.added += 1;
        }
    }
    if synced != Synced::default() {
        tracing::info!(file = %file.id, added = synced.added, removed = synced.removed, "external tracks synced");
    }
    Ok(synced)
}

/// Synchronization of all item versions; an error in one file does not stop the others.
pub async fn sync_items(state: &AppState, item_ids: &[Uuid]) -> Synced {
    let mut total = Synced::default();
    let files = match db_files::files_of_items(state.db(), item_ids).await {
        Ok(files) => files,
        Err(err) => {
            tracing::warn!(error = %err, "cannot load files for external track sync");
            return total;
        }
    };
    for file in &files {
        match sync_file(state, file).await {
            Ok(s) => total += s,
            Err(err) => tracing::warn!(file = %file.id, error = %err, "external track sync failed"),
        }
    }
    total
}
