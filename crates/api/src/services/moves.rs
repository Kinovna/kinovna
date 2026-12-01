//! Move detection and relink (server specification 5.17): a library file that disappeared from its path,
//! and a new finding with the same size and `quick_hash` are most likely the same file. The server only
//! suggests "file moved, update the path?", the admin changes the path.

use std::path::{Path, PathBuf};

use kinovna_db::files::{self as db_files, FileRow};
use kinovna_db::pending;
use kinovna_db::roots::{self, RootRow};
use kinovna_domain::paths::{resolve_in_root, split_rel_path};
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::source::SourceStatus;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::analysis::quick_hash_file;
use crate::services::external;
use crate::state::AppState;

/// Path of a local library file on disk (`None` = the root is missing or the path is invalid).
async fn local_path(state: &AppState, file: &FileRow) -> Option<PathBuf> {
    let root = roots::get(state.db(), file.root_id?).await.ok()??;
    resolve_in_root(Path::new(&root.mount_path), file.rel_path.as_deref()?).ok()
}

async fn hash_of(path: PathBuf) -> Option<[u8; 8]> {
    tokio::task::spawn_blocking(move || quick_hash_file(&path).ok())
        .await
        .ok()
        .flatten()
}

/// Library file that was most likely moved to `path` (same size and hash, original
/// path does not exist).
pub async fn moved_from(state: &AppState, path: &Path, size: u64) -> AppResult<Option<Uuid>> {
    let candidates = db_files::local_with_size(state.db(), size as i64).await?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let mut gone = Vec::new();
    for file in candidates {
        let exists = match local_path(state, &file).await {
            Some(p) => tokio::fs::try_exists(&p).await.unwrap_or(true),
            None => false,
        };
        if !exists {
            gone.push(file);
        }
    }
    if gone.is_empty() {
        return Ok(None);
    }
    let Some(hash) = hash_of(path.to_owned()).await else {
        return Ok(None);
    };
    for file in gone {
        if db_files::quick_hash(state.db(), file.id).await?.as_deref() == Some(&hash[..]) {
            return Ok(Some(file.id));
        }
    }
    Ok(None)
}

/// A file became unavailable: looks for it among findings in the queue and marks the relink suggestion.
pub async fn suggest_for_missing(state: &AppState, file: &FileRow) -> AppResult<()> {
    let (Some(size), Some(stored)) = (file.size, db_files::quick_hash(state.db(), file.id).await?)
    else {
        return Ok(());
    };
    for found in pending::with_size(state.db(), size).await? {
        if found.moved_file_id.is_some() {
            continue;
        }
        let Some(root) = roots::get(state.db(), found.root_id).await? else {
            continue;
        };
        let Ok(path) = resolve_in_root(Path::new(&root.mount_path), &found.rel_path) else {
            continue;
        };
        if hash_of(path).await.is_some_and(|h| h[..] == stored[..]) {
            pending::set_moved(state.db(), found.id, Some(file.id)).await?;
            tracing::info!(file = %file.id, to = %found.rel_path, "moved file detected");
            return Ok(());
        }
    }
    Ok(())
}

/// New location of the file.
pub enum RelinkTarget {
    Local { root_id: Uuid, rel_path: String },
    Url(String),
}

/// Changes the file location. A local target must exist and must not already be in the library; a finding in the
/// queue with the same path disappears. Returns `true` if the content differs (by `quick_hash`)
/// and the file needs to be analyzed again.
pub async fn relink(state: &AppState, file: &FileRow, target: RelinkTarget) -> AppResult<bool> {
    let changed = match target {
        RelinkTarget::Local { root_id, rel_path } => {
            if file.source_kind != "local" {
                return Err(AppError::field(
                    "rel_path",
                    "only local files can move to a storage folder",
                ));
            }
            let root: RootRow = roots::get(state.db(), root_id)
                .await?
                .ok_or_else(|| AppError::field("root_id", "storage root does not exist"))?;
            let rel = split_rel_path(&rel_path)
                .map_err(|e| AppError::field("rel_path", e.to_string()))?
                .join("/");
            let path = resolve_in_root(Path::new(&root.mount_path), &rel)
                .map_err(|e| AppError::field("rel_path", e.to_string()))?;
            if !path.is_file() {
                return Err(AppError::field("rel_path", "file does not exist"));
            }
            if let Some(other) = db_files::at_location(state.db(), root_id, &rel).await?
                && other.id != file.id
            {
                return Err(AppError::Conflict(format!(
                    "this file already belongs to {}",
                    owner(state, &other).await
                )));
            }
            let stored = db_files::quick_hash(state.db(), file.id).await?;
            let hash = hash_of(path).await;
            db_files::set_local_location(state.db(), file.id, root_id, &rel).await?;
            pending::delete_path(state.db(), root_id, &rel).await?;
            stored.is_none() || hash.map(|h| h.to_vec()) != stored
        }
        RelinkTarget::Url(url) => {
            if file.source_kind != "http" {
                return Err(AppError::field(
                    "url",
                    "only HTTP sources can change their URL",
                ));
            }
            let url = url.trim();
            if !(url.starts_with("http://") || url.starts_with("https://")) {
                return Err(AppError::field("url", "use an http(s) URL"));
            }
            db_files::set_url(state.db(), file.id, url).await?;
            true
        }
    };
    let file = db_files::file(state.db(), file.id)
        .await?
        .ok_or(AppError::NotFound)?;
    external::sync_file(state, &file).await?;
    state.events().publish(
        None,
        EventPayload::FileStatusChanged {
            file_id: file.id,
            status: SourceStatus::Ok,
        },
    );
    state.events().publish(
        None,
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(changed)
}

// ---------- searching for a moved file ----------

/// Candidate for the new location of a missing file.
#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct Located {
    pub root_id: Uuid,
    pub root_name: String,
    pub rel_path: String,
    pub size: u64,
    /// Same size as the original file.
    pub same_size: bool,
    /// Same content (`quick_hash`); `null` = not verified.
    pub same_content: Option<bool>,
    /// The file already belongs to another library title (`Name (year)`); it cannot be selected.
    pub in_library: Option<String>,
}

/// `Name (year)` of the title the file belongs to.
async fn owner(state: &AppState, file: &FileRow) -> String {
    match kinovna_db::items::get(state.db(), file.media_item_id).await {
        Ok(Some(item)) => match item.year {
            Some(year) => format!("{} ({year})", item.title),
            None => item.title,
        },
        _ => "another title".into(),
    }
}

#[derive(Debug, Clone, serde::Serialize, utoipa::ToSchema)]
pub struct LocateResult {
    pub candidates: Vec<Located>,
    /// Everything was searched (otherwise time ran out or there were too many results).
    pub complete: bool,
}

/// Maximum number of candidates and the maximum search time (large storage over the network).
const LOCATE_MAX: usize = 40;
const LOCATE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(45);
/// For how many candidates with the same size to verify the content.
const LOCATE_HASHES: usize = 5;

/// Lowercase without diacritics, separators (`.` `_` `-`…) as spaces.
fn fold(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect()
}

/// Search words (at least one, each at least 2 characters except numbers).
fn tokens(query: &str) -> Vec<String> {
    fold(query)
        .split_whitespace()
        .filter(|t| t.len() >= 2 || t.chars().all(|c| c.is_ascii_digit()))
        .map(str::to_owned)
        .collect()
}

/// Video files in all roots whose folder + name contains all the words.
fn walk_matching(
    roots: &[(Uuid, PathBuf, Vec<String>)],
    words: &[String],
    deadline: std::time::Instant,
) -> (Vec<(Uuid, String, u64)>, bool) {
    let mut out = Vec::new();
    for (root_id, mount, excluded) in roots {
        let mut stack: Vec<(PathBuf, String)> = vec![(mount.clone(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            if std::time::Instant::now() > deadline || out.len() >= LOCATE_MAX * 4 {
                return (out, false);
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if kinovna_domain::paths::is_system_name(&name) {
                    continue;
                }
                let child = if rel.is_empty() {
                    name.clone()
                } else {
                    format!("{rel}/{name}")
                };
                // without symlinks (they may lead outside the root) and without stat for every item
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    if !kinovna_domain::paths::is_excluded(&child, excluded) {
                        stack.push((entry.path(), child));
                    }
                } else if kind.is_file() && crate::services::scan::is_video(&name) {
                    let folder = rel.rsplit('/').next().unwrap_or("");
                    let haystack = fold(&format!("{folder} {name}"));
                    if words.iter().all(|w| haystack.contains(w.as_str())) {
                        let size = entry.metadata().map_or(0, |m| m.len());
                        out.push((*root_id, child, size));
                    }
                }
            }
        }
    }
    (out, true)
}

/// Searches for a new location of a missing local file: in all storage roots by
/// the words from `query` (folder and name) and among findings in the queue with the same size. Files
/// that are already in the library are omitted. Best first: same content, same size.
pub async fn locate(state: &AppState, file: &FileRow, query: &str) -> AppResult<LocateResult> {
    let words = tokens(query);
    if words.is_empty() {
        return Err(AppError::field("q", "type at least one word"));
    }
    let all_roots = roots::list(state.db()).await?;
    let names: std::collections::HashMap<Uuid, String> =
        all_roots.iter().map(|r| (r.id, r.name.clone())).collect();
    let walk: Vec<(Uuid, PathBuf, Vec<String>)> = all_roots
        .iter()
        .filter(|r| r.active)
        .map(|r| {
            (
                r.id,
                PathBuf::from(&r.mount_path),
                r.excluded_paths.0.clone(),
            )
        })
        .collect();
    let deadline = std::time::Instant::now() + LOCATE_DEADLINE;
    let (mut found, complete) = {
        let words = words.clone();
        tokio::task::spawn_blocking(move || walk_matching(&walk, &words, deadline))
            .await
            .map_err(|e| AppError::Internal(Box::new(e)))?
    };
    // findings in the queue with the same size (a renamed file)
    if let Some(size) = file.size {
        for p in pending::with_size(state.db(), size).await? {
            if !found
                .iter()
                .any(|(r, path, _)| *r == p.root_id && *path == p.rel_path)
            {
                found.push((p.root_id, p.rel_path, size as u64));
            }
        }
    }
    let original = file.size.map(|s| s as u64);
    let stored = db_files::quick_hash(state.db(), file.id).await?;
    let mut out = Vec::new();
    for (root_id, rel_path, size) in found {
        // what is already in the library is not the new home of this file: it is shown but cannot be selected
        let in_library = match db_files::at_location(state.db(), root_id, &rel_path).await? {
            Some(other) if other.id != file.id => Some(owner(state, &other).await),
            _ => None,
        };
        out.push(Located {
            in_library,
            root_name: names.get(&root_id).cloned().unwrap_or_default(),
            root_id,
            rel_path,
            same_size: original == Some(size),
            size,
            same_content: None,
        });
    }
    // the content is verified only for a few candidates with the same size (reading over the network)
    if let Some(stored) = stored {
        for c in out
            .iter_mut()
            .filter(|c| c.same_size && c.in_library.is_none())
            .take(LOCATE_HASHES)
        {
            let Some(root) = all_roots.iter().find(|r| r.id == c.root_id) else {
                continue;
            };
            let Ok(path) = resolve_in_root(Path::new(&root.mount_path), &c.rel_path) else {
                continue;
            };
            c.same_content = hash_of(path).await.map(|h| h[..] == stored[..]);
        }
    }
    out.sort_by(|a, b| {
        (
            a.in_library.is_some(),
            b.same_content == Some(true),
            b.same_size,
        )
            .cmp(&(
                b.in_library.is_some(),
                a.same_content == Some(true),
                a.same_size,
            ))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    let complete = complete && out.len() <= LOCATE_MAX;
    out.truncate(LOCATE_MAX);
    Ok(LocateResult {
        candidates: out,
        complete,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folding_and_words() {
        assert_eq!(fold("Zrádci.Podcast_S01-E02"), "zradci podcast s01 e02");
        assert_eq!(
            tokens("Clash of the Titans (1981)"),
            vec!["clash", "of", "the", "titans", "1981"]
        );
        assert!(tokens("  - ").is_empty());
    }
}
