//! "Move to library" when adding files: files added from another storage (typically
//! downloads) are moved in the background to the title's folder on the chosen storage – into the existing folder of
//! the series and season, otherwise into `Shows/Name (year)/Season 01`, for a movie `Movies/Name (year)`.
//!
//! The move goes through `host.files.move` (the same as Files and Disk unification): between disks it is a copy
//! and deletion of the original, version paths and external tracks in the library are adjusted automatically. Nothing is
//! overwritten – if the same name exists at the target, the file stays in place (and keeps
//! working in the library). An interrupted move (restart) leaves the file in its original place.

use std::collections::HashMap;

use kinovna_db::files as db_files;
use kinovna_db::items;
use kinovna_db::roots::{self, RootRow};
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::files::{FileTarget, FilesHost};
use kinovna_plugin_sdk::folders::title_dir;
use uuid::Uuid;

use crate::services::host_files::HostFiles;
use crate::state::AppState;

/// Name for move records in the log (instead of a plugin).
const ORIGIN: &str = "library";

fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

/// Title folder name `Name (year)` without characters that are not allowed in file names.
pub fn folder_name(title: &str, year: Option<i16>) -> String {
    let clean: String = title
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
    let clean = clean.trim_end_matches(['.', ' ']);
    match year {
        Some(y) => format!("{clean} ({y})"),
        None => clean.to_owned(),
    }
}

/// Most frequent value (on a tie the first alphabetically, so the result does not depend on order).
fn most_common(values: impl Iterator<Item = String>) -> Option<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for v in values.filter(|v| !v.is_empty()) {
        *counts.entry(v).or_default() += 1;
    }
    counts
        .into_iter()
        .max_by(|(a, x), (b, y)| x.cmp(y).then_with(|| b.cmp(a)))
        .map(|(v, _)| v)
}

/// The title the file belongs to.
pub struct Title<'a> {
    pub episode: bool,
    pub season: Option<i16>,
    pub name: &'a str,
    pub year: Option<i16>,
}

/// Target folder in the root: the season folder where the series files already are; otherwise the title folder (by
/// its files in the root) + `Season NN`; otherwise `<top>/Name (year)` (+ `Season NN`).
/// `existing` = title files in the target root (path, season), `top` = the most frequent first-level
/// folder of titles of the same kind in the root.
pub fn target_dir(
    title: &Title<'_>,
    existing: &[(String, Option<i16>)],
    top: Option<&str>,
) -> String {
    let season_dir = title.season.map(|s| {
        if s == 0 {
            "Specials".to_owned()
        } else {
            format!("Season {s:02}")
        }
    });
    if title.episode
        && let Some(dir) = most_common(
            existing
                .iter()
                .filter(|(_, s)| title.season.is_some() && *s == title.season)
                .map(|(p, _)| parent(p).to_owned()),
        )
    {
        return dir;
    }
    let with_season = |dir: String| match (&season_dir, title.episode) {
        (Some(season), true) => join(&dir, season),
        _ => dir,
    };
    if let Some(dir) = most_common(existing.iter().map(|(p, _)| title_dir(title.episode, p))) {
        return with_season(dir);
    }
    let top = top.unwrap_or(if title.episode { "Shows" } else { "Movies" });
    with_season(join(top, &folder_name(title.name, title.year)))
}

/// Moves files in the background (one by one; the result in the log).
pub fn spawn(state: AppState, target_root: Uuid, file_ids: Vec<Uuid>) {
    tokio::spawn(async move {
        for id in file_ids {
            match move_file(&state, target_root, id).await {
                Ok(Some(path)) => {
                    tracing::info!(file = %id, to = %path, "file moved into the library")
                }
                Ok(None) => tracing::info!(file = %id, "file already in its library folder"),
                Err(err) => {
                    tracing::warn!(file = %id, error = %err, "file not moved into the library")
                }
            }
        }
    });
}

/// The item's title: for an episode and season the series, otherwise the item itself.
async fn title_of(state: &AppState, item: &items::ItemRow) -> Result<items::ItemRow, String> {
    let mut current = item.clone();
    while matches!(current.kind.as_str(), "episode" | "season") {
        let Some(parent) = current.parent_id else {
            break;
        };
        current = items::get(state.db(), parent)
            .await
            .map_err(|e| e.to_string())?
            .ok_or("the parent title is no longer in the library")?;
    }
    Ok(current)
}

/// Storage where the item's title has the most files (the default target of "Move to library").
pub async fn title_root(state: &AppState, item: &items::ItemRow) -> Option<Uuid> {
    let title = title_of(state, item).await.ok()?;
    roots::title_root(state.db(), title.id).await.ok().flatten()
}

/// Verifies that the move storage exists, is active and writable.
pub async fn check_root(state: &AppState, root_id: Uuid) -> Result<RootRow, String> {
    let root = roots::get(state.db(), root_id)
        .await
        .map_err(|e| e.to_string())?
        .filter(|r| r.active)
        .ok_or_else(|| "unknown storage root".to_owned())?;
    if !root.writable {
        return Err(format!("{} is read-only", root.name));
    }
    Ok(root)
}

async fn move_file(
    state: &AppState,
    target_root: Uuid,
    file_id: Uuid,
) -> Result<Option<String>, String> {
    let db = state.db();
    let file = db_files::file(db, file_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the file is no longer in the library")?;
    let (Some(source_root), Some(rel)) = (file.root_id, file.rel_path.clone()) else {
        return Err("not a file in a storage root".into());
    };
    let root = check_root(state, target_root).await?;
    let item = items::get(db, file.media_item_id)
        .await
        .map_err(|e| e.to_string())?
        .ok_or("the title is no longer in the library")?;
    // for an episode the series (via the season), otherwise the item itself
    let title_row = title_of(state, &item).await?;
    let season = if item.kind == "episode" {
        match item.season_number {
            Some(n) => Some(n),
            None => match item.parent_id {
                Some(id) => items::get(db, id)
                    .await
                    .map_err(|e| e.to_string())?
                    .and_then(|s| s.season_number),
                None => None,
            },
        }
    } else {
        None
    };
    if item.kind == "episode" && title_row.kind != "series" {
        return Err("the episode has no series".into());
    }
    let existing: Vec<(String, Option<i16>)> =
        roots::title_files_on_root(db, root.id, title_row.id)
            .await
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|(p, _)| !(source_root == root.id && *p == rel))
            .collect();
    let top = roots::top_folder(db, root.id, &item.kind)
        .await
        .map_err(|e| e.to_string())?;
    let title = Title {
        episode: item.kind == "episode",
        season,
        name: &title_row.title,
        year: title_row.year,
    };
    let dir = target_dir(&title, &existing, top.as_deref());
    if source_root == root.id && parent(&rel) == dir {
        return Ok(None);
    }
    HostFiles::ensure_dir(&root, &dir)
        .await
        .map_err(|e| format!("{dir}: {e}"))?;
    let host = HostFiles(state.clone());
    let to = join(&dir, name_of(&rel));
    let target = |path: &str| FileTarget {
        root_id: root.id,
        path: path.to_owned(),
    };
    host.move_to(
        ORIGIN,
        FileTarget {
            root_id: source_root,
            path: rel.clone(),
        },
        target(&to),
    )
    .await
    .map_err(|e| format!("{rel} → {}: {to}: {e}", root.name))?;
    // external subtitles and audio next to the video go with it (an error there does not stop the video move)
    let tracks = db_files::external_tracks(db, &[file_id])
        .await
        .map_err(|e| e.to_string())?;
    for track in tracks
        .into_iter()
        .filter(|t| t.root_id == Some(source_root))
    {
        let track_to = join(&dir, name_of(&track.path));
        if let Err(e) = host
            .move_to(
                ORIGIN,
                FileTarget {
                    root_id: source_root,
                    path: track.path.clone(),
                },
                target(&track_to),
            )
            .await
        {
            tracing::warn!(file = %file_id, track = %track.path, error = %e, "external track not moved");
        }
    }
    // the empty release folder at the source is removed (not the storage root)
    let source_dir = parent(&rel);
    if !source_dir.is_empty()
        && let Ok(list) = host.list(source_root, source_dir).await
        && list.is_empty()
    {
        let _ = host.delete(ORIGIN, source_root, source_dir, false).await;
    }
    state.events().publish(
        None,
        EventPayload::ItemUpdated {
            item_id: title_row.id,
        },
    );
    Ok(Some(format!("{}: {to}", root.name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn episode(season: i16) -> Title<'static> {
        Title {
            episode: true,
            season: Some(season),
            name: "Good Cop/Bad Cop",
            year: Some(2025),
        }
    }

    #[test]
    fn folder_names() {
        assert_eq!(
            folder_name("Good Cop/Bad Cop", Some(2025)),
            "Good Cop Bad Cop (2025)"
        );
        assert_eq!(folder_name("What?: Really.", None), "What Really");
        assert_eq!(
            folder_name("Dunaj, k vašim službám", Some(2023)),
            "Dunaj, k vašim službám (2023)"
        );
    }

    #[test]
    fn existing_season_folder_wins() {
        let existing = vec![
            ("Shows/GCBC (2025)/Season 01/e1.mkv".to_owned(), Some(1)),
            ("Shows/GCBC (2025)/Season 01/e2.mkv".to_owned(), Some(1)),
            ("Shows/GCBC (2025)/S2/e1.mkv".to_owned(), Some(2)),
        ];
        assert_eq!(
            target_dir(&episode(2), &existing, Some("Shows")),
            "Shows/GCBC (2025)/S2"
        );
        // new season into the series folder
        assert_eq!(
            target_dir(&episode(3), &existing, Some("Shows")),
            "Shows/GCBC (2025)/Season 03"
        );
    }

    #[test]
    fn new_titles_go_under_the_top_folder() {
        assert_eq!(
            target_dir(&episode(1), &[], Some("Serialy")),
            "Serialy/Good Cop Bad Cop (2025)/Season 01"
        );
        assert_eq!(
            target_dir(&episode(1), &[], None),
            "Shows/Good Cop Bad Cop (2025)/Season 01"
        );
        let movie = Title {
            episode: false,
            season: None,
            name: "Air",
            year: Some(2023),
        };
        assert_eq!(target_dir(&movie, &[], None), "Movies/Air (2023)");
        let existing = vec![("Movies/Air (2023)/Air 4K.mkv".to_owned(), None)];
        assert_eq!(
            target_dir(&movie, &existing, Some("Filmy")),
            "Movies/Air (2023)"
        );
    }
}
