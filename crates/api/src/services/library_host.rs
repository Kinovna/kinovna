//! Library and watch state for extensions (`LibraryHost`): extensions have no direct access
//! to the database, they get only this view.

use std::collections::HashMap;

use kinovna_db::files as db_files;
use kinovna_db::items::{self, ItemRow};
use kinovna_db::playback as db_playback;
use kinovna_extensions::host::{
    IndexedItem, ItemInfo, ItemProgress, LibraryFile, LibraryHost, WatchedItem,
};
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::services::external_ids::{self, item_ref};
use kinovna_extensions::segments::{MediaSegment, SegmentFile};

/// At most this many segments per file from one plugin.
const MAX_SEGMENTS: usize = 50;
use crate::services::watch;
use crate::state::AppState;

pub struct HostLibrary(pub AppState);

fn ext(err: impl std::fmt::Display) -> ExtError {
    ExtError::Other(err.to_string())
}

impl HostLibrary {
    /// Series of an episode (via the season) or of a season.
    pub(crate) async fn series_of(&self, item: &ItemRow) -> ExtResult<Option<ItemRow>> {
        let db = self.0.db();
        let mut parent = item.parent_id;
        while let Some(id) = parent {
            let Some(row) = items::get(db, id).await.map_err(ext)? else {
                return Ok(None);
            };
            if row.kind == "series" {
                return Ok(Some(row));
            }
            parent = row.parent_id;
        }
        Ok(None)
    }

    /// Items with the moment of change as `WatchedItem` (deleted items are skipped).
    async fn with_info(&self, rows: Vec<(Uuid, OffsetDateTime)>) -> ExtResult<Vec<WatchedItem>> {
        let ids: Vec<Uuid> = rows.iter().map(|(id, _)| *id).collect();
        let mut by_id: HashMap<Uuid, ItemRow> = items::get_many(self.0.db(), &ids)
            .await
            .map_err(ext)?
            .into_iter()
            .map(|r| (r.id, r))
            .collect();
        let mut out = Vec::new();
        for (id, watched_at) in rows {
            if let Some(row) = by_id.remove(&id) {
                out.push(WatchedItem {
                    info: self.info(row).await?,
                    watched_at,
                });
            }
        }
        Ok(out)
    }

    async fn info(&self, item: ItemRow) -> ExtResult<ItemInfo> {
        let series = match item.kind.as_str() {
            "episode" | "season" => self.series_of(&item).await?,
            _ => None,
        };
        let duration_ms = db_files::files_of_items(self.0.db(), &[item.id])
            .await
            .map_err(ext)?
            .into_iter()
            .find_map(|f| f.duration_ms)
            .map(|d| d.max(0) as u64)
            .or_else(|| item.runtime_minutes.map(|m| m.max(0) as u64 * 60_000));
        let series = match &series {
            Some(s) => Some(item_ref(&self.0, s).await.map_err(ext)?),
            None => None,
        };
        Ok(ItemInfo {
            item: item_ref(&self.0, &item).await.map_err(ext)?,
            series,
            duration_ms,
        })
    }
}

#[async_trait]
impl LibraryHost for HostLibrary {
    async fn item(&self, id: Uuid) -> ExtResult<Option<ItemInfo>> {
        match items::get(self.0.db(), id).await.map_err(ext)? {
            Some(row) => Ok(Some(self.info(row).await?)),
            None => Ok(None),
        }
    }

    async fn find(&self, kind: ItemKind, provider: &str, id: &str) -> ExtResult<Option<Uuid>> {
        let kind = match kind {
            ItemKind::Movie => "movie",
            ItemKind::Series => "series",
            _ => return Ok(None),
        };
        external_ids::find(&self.0, kind, provider, id)
            .await
            .map_err(ext)
    }

    async fn episode(&self, series_id: Uuid, season: u16, episode: u16) -> ExtResult<Option<Uuid>> {
        let episodes = items::episodes_of_series(self.0.db(), series_id)
            .await
            .map_err(ext)?;
        Ok(episodes
            .into_iter()
            .find(|e| {
                e.season_number == Some(season as i16)
                    && e.episode_number.is_some_and(|start| {
                        let end = e.episode_number_end.unwrap_or(start);
                        (start..=end).contains(&(episode as i16))
                    })
            })
            .map(|e| e.id))
    }

    async fn watched(
        &self,
        user_id: Uuid,
        since: Option<OffsetDateTime>,
    ) -> ExtResult<Vec<WatchedItem>> {
        let db = self.0.db();
        let rows = db_playback::watched_items(db, user_id, since)
            .await
            .map_err(ext)?;
        self.with_info(rows).await
    }

    async fn unwatched(
        &self,
        user_id: Uuid,
        since: Option<OffsetDateTime>,
    ) -> ExtResult<Vec<WatchedItem>> {
        let db = self.0.db();
        let rows = db_playback::unwatched_items(db, user_id, since)
            .await
            .map_err(ext)?;
        self.with_info(rows).await
    }

    async fn in_progress(
        &self,
        user_id: Uuid,
        since: Option<OffsetDateTime>,
    ) -> ExtResult<Vec<WatchedItem>> {
        let db = self.0.db();
        let rows = db_playback::in_progress_items(db, user_id, since)
            .await
            .map_err(ext)?;
        self.with_info(rows).await
    }

    async fn without_external_id(
        &self,
        provider: &str,
        after: Option<Uuid>,
        limit: u32,
    ) -> ExtResult<Vec<ItemRef>> {
        // TMDB and IMDb are item columns, filled in by metadata (not by extensions)
        if matches!(provider, external_ids::TMDB | external_ids::IMDB) {
            return Ok(Vec::new());
        }
        let db = self.0.db();
        let ids = kinovna_db::external_ids::items_without(db, provider, after, limit)
            .await
            .map_err(ext)?;
        let mut rows = items::get_many(db, &ids).await.map_err(ext)?;
        rows.sort_by_key(|r| r.id);
        let mut out = Vec::with_capacity(rows.len());
        for row in &rows {
            out.push(external_ids::item_ref(&self.0, row).await.map_err(ext)?);
        }
        Ok(out)
    }

    async fn index(&self) -> ExtResult<Vec<IndexedItem>> {
        let db = self.0.db();
        let mut extra: HashMap<Uuid, Vec<(String, String)>> = HashMap::new();
        for (item, provider, id) in kinovna_db::external_ids::all(db).await.map_err(ext)? {
            extra.entry(item).or_default().push((provider, id));
        }
        let rows = items::index_rows(db).await.map_err(ext)?;
        let number = |n: Option<i16>| n.and_then(|n| u16::try_from(n).ok());
        Ok(rows
            .into_iter()
            .filter_map(|(id, kind, series, season, episode, end, tmdb, imdb)| {
                let kind = crate::services::library::parse_kind(&kind)?;
                let mut external_ids: std::collections::BTreeMap<String, String> =
                    extra.remove(&id).unwrap_or_default().into_iter().collect();
                if let Some(t) = tmdb {
                    external_ids.insert(external_ids::TMDB.into(), t.to_string());
                }
                if let Some(i) = imdb {
                    external_ids.insert(external_ids::IMDB.into(), i);
                }
                Some(IndexedItem {
                    id,
                    kind,
                    series_id: series,
                    season: number(season),
                    episode: number(episode),
                    episode_end: number(end),
                    external_ids,
                })
            })
            .collect())
    }

    async fn progress(&self, user_id: Uuid, item_id: Uuid) -> ExtResult<Option<ItemProgress>> {
        Ok(db_playback::state(self.0.db(), user_id, item_id)
            .await
            .map_err(ext)?
            .map(|s| ItemProgress {
                position_ms: s.position_ms.max(0) as u64,
                duration_ms: s.duration_ms.map(|d| d.max(0) as u64),
                watched: s.watched,
                updated_at: s.updated_at,
            }))
    }

    async fn set_position(
        &self,
        origin: &str,
        user_id: Uuid,
        item_id: Uuid,
        position_ms: u64,
    ) -> ExtResult<()> {
        self.set_position_at(origin, user_id, item_id, position_ms, None)
            .await
    }

    async fn set_position_at(
        &self,
        origin: &str,
        user_id: Uuid,
        item_id: Uuid,
        position_ms: u64,
        at: Option<OffsetDateTime>,
    ) -> ExtResult<()> {
        let info = self.item(item_id).await?.ok_or(ExtError::NotFound)?;
        // time at the service, not the import time (otherwise the import would reorder "Continue watching"); not from the future
        let now = OffsetDateTime::now_utc();
        db_playback::set_position(
            self.0.db(),
            user_id,
            item_id,
            position_ms as i64,
            info.duration_ms.map(|d| d as i64),
            at.map_or(now, |t| t.min(now)),
        )
        .await
        .map_err(ext)?;
        tracing::debug!(%item_id, origin, "playback position set by extension");
        Ok(())
    }

    async fn set_external_id(
        &self,
        origin: &str,
        item_id: Uuid,
        provider: &str,
        id: Option<&str>,
    ) -> ExtResult<()> {
        external_ids::set(&self.0, item_id, provider, id)
            .await
            .map_err(|e| match e {
                crate::error::AppError::NotFound => ExtError::NotFound,
                other => ExtError::Invalid(other.to_string()),
            })?;
        tracing::debug!(%item_id, provider, origin, "external id set by extension");
        Ok(())
    }

    async fn is_watched(&self, user_id: Uuid, item_id: Uuid) -> ExtResult<bool> {
        Ok(db_playback::state(self.0.db(), user_id, item_id)
            .await
            .map_err(ext)?
            .is_some_and(|s| s.watched))
    }

    async fn set_watched(
        &self,
        origin: &str,
        user_id: Uuid,
        item_id: Uuid,
        watched: bool,
    ) -> ExtResult<()> {
        self.set_watched_at(origin, user_id, item_id, watched, None)
            .await
    }

    async fn library_files(
        &self,
        root_id: Option<Uuid>,
        after: Option<Uuid>,
        limit: u32,
    ) -> ExtResult<Vec<LibraryFile>> {
        let rows = db_files::local_page(self.0.db(), root_id, after, limit)
            .await
            .map_err(ext)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(info) = self.item(row.media_item_id).await? else {
                continue;
            };
            out.push(LibraryFile {
                file_id: row.id,
                root_id: row.root_id,
                rel_path: row.rel_path,
                label: row.label,
                info,
            });
        }
        Ok(out)
    }

    async fn segment_files(
        &self,
        origin: &str,
        after: Option<Uuid>,
        limit: u32,
    ) -> ExtResult<Vec<SegmentFile>> {
        let rows = kinovna_db::segments::unscanned(self.0.db(), origin, after, limit)
            .await
            .map_err(ext)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(info) = self.item(row.media_item_id).await? else {
                continue;
            };
            out.push(SegmentFile {
                file_id: row.file_id,
                info,
                path: std::path::Path::new(&row.mount_path)
                    .join(&row.rel_path)
                    .to_string_lossy()
                    .into_owned(),
                duration_ms: row.duration_ms.map(|d| d.max(0) as u64),
            });
        }
        Ok(out)
    }

    async fn set_segments(
        &self,
        origin: &str,
        file_id: Uuid,
        segments: Vec<MediaSegment>,
    ) -> ExtResult<()> {
        let file = db_files::file(self.0.db(), file_id)
            .await
            .map_err(ext)?
            .ok_or(ExtError::NotFound)?;
        if segments.len() > MAX_SEGMENTS {
            return Err(ExtError::Invalid(format!(
                "at most {MAX_SEGMENTS} segments per file"
            )));
        }
        let duration = file.duration_ms.filter(|d| *d > 0).map(|d| d as u64);
        let mut rows = Vec::with_capacity(segments.len());
        for s in &segments {
            if s.end_ms <= s.start_ms || duration.is_some_and(|d| s.start_ms >= d) {
                return Err(ExtError::Invalid(format!(
                    "invalid {} segment {}–{} ms",
                    s.kind.as_str(),
                    s.start_ms,
                    s.end_ms
                )));
            }
            // an end past the end of the file is shortened (subtitles up to the very end)
            let end = duration.map_or(s.end_ms, |d| s.end_ms.min(d));
            rows.push((s.kind.as_str().to_owned(), s.start_ms as i64, end as i64));
        }
        let mut conn = self.0.db().acquire().await.map_err(ext)?;
        kinovna_db::segments::replace(&mut conn, file_id, origin, &rows, OffsetDateTime::now_utc())
            .await
            .map_err(ext)?;
        tracing::debug!(%file_id, origin, count = rows.len(), "media segments set by extension");
        Ok(())
    }

    async fn set_watched_at(
        &self,
        origin: &str,
        user_id: Uuid,
        item_id: Uuid,
        watched: bool,
        at: Option<OffsetDateTime>,
    ) -> ExtResult<()> {
        watch::set_watched_by(&self.0, Some(origin), user_id, item_id, watched, at)
            .await
            .map_err(ext)
    }
}
