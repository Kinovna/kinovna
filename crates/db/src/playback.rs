//! Playback state (`playback_state`) and track preferences (`track_preferences`), server specification 5.16.

use sqlx::{FromRow, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::items::ItemRow;

#[derive(Debug, Clone, FromRow)]
pub struct StateRow {
    pub media_item_id: Uuid,
    pub media_file_id: Option<Uuid>,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    pub watched: bool,
    pub watch_count: i32,
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
    pub last_played_at: Option<OffsetDateTime>,
    pub updated_at: OffsetDateTime,
}

const COLUMNS: &str =
    "SELECT media_item_id, media_file_id, position_ms, duration_ms, watched, watch_count,
    audio_language, subtitle_language, last_played_at, updated_at FROM playback_state";

pub async fn state(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_id: Uuid,
) -> sqlx::Result<Option<StateRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{COLUMNS} WHERE user_id = ? AND media_item_id = ?"
    )))
    .bind(user_id)
    .bind(item_id)
    .fetch_optional(db)
    .await
}

/// State of multiple items at once (listings, home screen).
pub async fn states(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_ids: &[Uuid],
) -> sqlx::Result<Vec<StateRow>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(COLUMNS);
    q.push(" WHERE user_id = ")
        .push_bind(user_id)
        .push(" AND media_item_id IN (");
    let mut sep = q.separated(", ");
    for id in item_ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

/// Reported playback progress. `watched` has already been evaluated by the domain (watched = the position is reset).
pub struct Progress<'a> {
    pub user_id: Uuid,
    pub item_id: Uuid,
    pub file_id: Option<Uuid>,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    pub watched: bool,
    pub audio_language: Option<&'a str>,
    pub subtitle_language: Option<&'a str>,
    pub now: OffsetDateTime,
}

pub async fn save_progress(db: impl MySqlExecutor<'_>, p: &Progress<'_>) -> sqlx::Result<()> {
    // completion increases the watch count only on the transition to watched
    sqlx::query(
        "INSERT INTO playback_state (user_id, media_item_id, media_file_id, position_ms, duration_ms, watched,
           watch_count, audio_language, subtitle_language, last_played_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE
           watch_count = watch_count + IF(VALUES(watched) AND NOT watched, 1, 0),
           media_file_id = VALUES(media_file_id), position_ms = VALUES(position_ms),
           duration_ms = COALESCE(VALUES(duration_ms), duration_ms), watched = VALUES(watched) OR (watched AND VALUES(position_ms) = 0),
           audio_language = VALUES(audio_language), subtitle_language = VALUES(subtitle_language),
           last_played_at = VALUES(last_played_at), updated_at = VALUES(updated_at)",
    )
    .bind(p.user_id)
    .bind(p.item_id)
    .bind(p.file_id)
    .bind(p.position_ms)
    .bind(p.duration_ms)
    .bind(p.watched)
    .bind(i32::from(p.watched))
    .bind(p.audio_language)
    .bind(p.subtitle_language)
    .bind(p.now)
    .bind(p.now)
    .execute(db)
    .await?;
    Ok(())
}

/// Manual mark as watched / unwatched (the position is reset).
pub async fn set_watched(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_ids: &[Uuid],
    watched: bool,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    if item_ids.is_empty() {
        return Ok(());
    }
    let mut q = QueryBuilder::new(
        "INSERT INTO playback_state (user_id, media_item_id, position_ms, watched, watch_count, updated_at) ",
    );
    q.push_values(item_ids, |mut b, id| {
        b.push_bind(user_id)
            .push_bind(*id)
            .push_bind(0i64)
            .push_bind(watched)
            .push_bind(i32::from(watched))
            .push_bind(now);
    });
    q.push(
        " ON DUPLICATE KEY UPDATE watch_count = watch_count + IF(VALUES(watched) AND NOT watched, 1, 0),
          watched = VALUES(watched), position_ms = 0, updated_at = VALUES(updated_at)",
    );
    q.build().execute(db).await?;
    Ok(())
}

/// Partially watched items (at least 5 % of the duration, not watched), most recently played first. An episode
/// after which the user has watched a later one in the series is omitted (they continued on).
pub async fn in_progress(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    limit: u32,
    min_ratio: f64,
    min_ms: i64,
) -> sqlx::Result<Vec<StateRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{COLUMNS} WHERE user_id = ? AND NOT watched AND position_ms > 0
           AND (CASE WHEN duration_ms > 0 THEN position_ms >= duration_ms * ?
                     ELSE position_ms >= ? END)
           AND NOT EXISTS (
             SELECT 1 FROM media_items e
             JOIN media_items se ON se.id = e.parent_id
             JOIN media_items se2 ON se2.parent_id = se.parent_id
             JOIN media_items e2 ON e2.parent_id = se2.id
             JOIN playback_state p2 ON p2.media_item_id = e2.id AND p2.user_id = playback_state.user_id
             WHERE e.id = playback_state.media_item_id AND e.kind = 'episode' AND p2.watched
               AND e2.season_number > 0
               AND (e2.season_number > e.season_number
                    OR (e2.season_number = e.season_number AND e2.episode_number > e.episode_number)))
         ORDER BY COALESCE(last_played_at, updated_at) DESC LIMIT ?"
    )))
    .bind(user_id)
    .bind(min_ratio)
    .bind(min_ms)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// "Next episode": in every series where the user has watched something, the first unwatched
/// episode with a file after the last watched one (specials do not count). A series with a partially watched
/// episode (at least `min_ratio` of the duration, without a duration `min_ms`) after the last watched one is
/// in "Continue watching" ([`in_progress`], same rule) and is omitted entirely. Ordered by
/// the last event: watching the series, or a file of that episode arriving (a new season
/// of a fully watched series moves forward).
pub async fn next_up(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    min_ratio: f64,
    min_ms: i64,
    limit: u32,
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "WITH started AS (
           SELECT se.parent_id AS sid, MAX(COALESCE(p.last_played_at, p.updated_at)) AS act,
             MAX(CASE WHEN p.watched AND e.season_number > 0
                      THEN e.season_number * 10000 + e.episode_number END) AS lw,
             MAX(CASE WHEN NOT p.watched AND p.position_ms > 0
                       AND (CASE WHEN p.duration_ms > 0 THEN p.position_ms >= p.duration_ms * ?
                                 ELSE p.position_ms >= ? END)
                      THEN e.season_number * 10000 + e.episode_number END) AS resume
           FROM playback_state p
           JOIN media_items e ON e.id = p.media_item_id AND e.kind = 'episode'
           JOIN media_items se ON se.id = e.parent_id
           WHERE p.user_id = ? AND (p.watched OR p.position_ms > 0)
           GROUP BY se.parent_id
         ), nxt AS (
           SELECT x.act, (
             SELECT e.id FROM media_items s
             JOIN media_items e ON e.parent_id = s.id AND e.kind = 'episode'
             WHERE s.parent_id = x.sid AND s.season_number > 0
               AND e.season_number * 10000 + e.episode_number > x.lw
               AND EXISTS (SELECT 1 FROM media_files f WHERE f.media_item_id = e.id AND f.status = 'ok')
               AND NOT EXISTS (SELECT 1 FROM playback_state w
                               WHERE w.user_id = ? AND w.media_item_id = e.id AND w.watched)
             ORDER BY e.season_number, e.episode_number LIMIT 1) AS id
           FROM started x
           WHERE x.lw IS NOT NULL AND (x.resume IS NULL OR x.resume < x.lw)
         )
         SELECT n.id FROM nxt n
         WHERE n.id IS NOT NULL
         ORDER BY GREATEST(n.act, COALESCE((SELECT MAX(f.added_at) FROM media_files f
                                            WHERE f.media_item_id = n.id AND f.status = 'ok'), n.act)) DESC
         LIMIT ?",
    )
    .bind(min_ratio)
    .bind(min_ms)
    .bind(user_id)
    .bind(user_id)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// Episodes of a series that have a file, in season and episode order.
pub async fn playable_episodes(
    db: impl MySqlExecutor<'_>,
    series_id: Uuid,
) -> sqlx::Result<Vec<ItemRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM media_items i JOIN media_items s ON s.id = i.parent_id
         WHERE s.parent_id = ? AND i.kind = 'episode'
           AND EXISTS (SELECT 1 FROM media_files f WHERE f.media_item_id = i.id AND f.status = 'ok')
         ORDER BY s.season_number = 0, i.season_number, i.episode_number",
        crate::items::COLUMNS
    )))
    .bind(series_id)
    .fetch_all(db)
    .await
}

/// Number of unwatched episodes with a file under series and seasons.
pub async fn unwatched_counts(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    parent_ids: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, i64)>> {
    if parent_ids.is_empty() {
        return Ok(Vec::new());
    }
    // Episodes directly under an item (season, series without seasons) and in the seasons of a series as two
    // joins via the `parent_id` index. A single join with `OR … IN (SELECT …)` does not use the index and
    // took seconds on a large library (tens of thousands of episodes).
    let mut q = QueryBuilder::new(
        "SELECT x.pid, COUNT(*) FROM (
           SELECT e.parent_id AS pid, e.id AS eid FROM media_items e
           WHERE e.kind = 'episode' AND e.parent_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in parent_ids {
        sep.push_bind(*id);
    }
    q.push(
        ")
           UNION ALL
           SELECT s.parent_id, e.id FROM media_items s
           JOIN media_items e ON e.parent_id = s.id AND e.kind = 'episode'
           WHERE s.parent_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in parent_ids {
        sep.push_bind(*id);
    }
    q.push(
        ")
         ) x
         WHERE EXISTS (SELECT 1 FROM media_files f WHERE f.media_item_id = x.eid)
           AND NOT EXISTS (SELECT 1 FROM playback_state w
                           WHERE w.user_id = ",
    );
    q.push_bind(user_id).push(
        " AND w.media_item_id = x.eid AND w.watched)
         GROUP BY x.pid",
    );
    q.build_query_as().fetch_all(db).await
}

/// Series and seasons in which the user has at least one episode watched or partially watched
/// (there is something to cancel). The same two joins via `parent_id` as [`unwatched_counts`].
pub async fn started_containers(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    parent_ids: &[Uuid],
) -> sqlx::Result<Vec<Uuid>> {
    if parent_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT DISTINCT x.pid FROM (
           SELECT e.parent_id AS pid, e.id AS eid FROM media_items e
           WHERE e.kind = 'episode' AND e.parent_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in parent_ids {
        sep.push_bind(*id);
    }
    q.push(
        ")
           UNION ALL
           SELECT s.parent_id, e.id FROM media_items s
           JOIN media_items e ON e.parent_id = s.id AND e.kind = 'episode'
           WHERE s.parent_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in parent_ids {
        sep.push_bind(*id);
    }
    q.push(
        ")
         ) x
         JOIN playback_state w ON w.media_item_id = x.eid AND w.user_id = ",
    );
    q.push_bind(user_id)
        .push(" WHERE w.watched OR w.position_ms > 0");
    q.build_query_scalar().fetch_all(db).await
}

// ---------- track preferences ----------

#[derive(Debug, Clone, FromRow)]
pub struct TrackPreference {
    pub audio_language: Option<String>,
    pub subtitle_language: Option<String>,
    pub subtitles_off: bool,
}

pub async fn preference(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_id: Uuid,
) -> sqlx::Result<Option<TrackPreference>> {
    sqlx::query_as(
        "SELECT audio_language, subtitle_language, subtitles_off FROM track_preferences
         WHERE user_id = ? AND item_id = ?",
    )
    .bind(user_id)
    .bind(item_id)
    .fetch_optional(db)
    .await
}

pub async fn save_preference(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_id: Uuid,
    pref: &TrackPreference,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO track_preferences (user_id, item_id, audio_language, subtitle_language, subtitles_off, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE audio_language = VALUES(audio_language),
           subtitle_language = VALUES(subtitle_language), subtitles_off = VALUES(subtitles_off),
           updated_at = VALUES(updated_at)",
    )
    .bind(user_id)
    .bind(item_id)
    .bind(&pref.audio_language)
    .bind(&pref.subtitle_language)
    .bind(pref.subtitles_off)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Selected version for a series/movie.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct PreferredVersion {
    /// Version key (label or resolution), carries the choice over to other episodes of the series.
    pub label: String,
    /// Exactly the selected file (versions with the same label are told apart by it).
    pub file_id: Option<Uuid>,
    /// The selected version was an external link (for episodes with multiple versions of the same label).
    pub remote: Option<bool>,
}

/// Selected version for a series/movie, `None` = automatic.
pub async fn preferred_version(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_id: Uuid,
) -> sqlx::Result<Option<PreferredVersion>> {
    sqlx::query_as(
        "SELECT version_label AS label, version_file_id AS file_id, version_remote AS remote
         FROM track_preferences WHERE user_id = ? AND item_id = ? AND version_label IS NOT NULL",
    )
    .bind(user_id)
    .bind(item_id)
    .fetch_optional(db)
    .await
}

/// Saves the selected version (`None` = back to automatic selection); does not change track languages.
pub async fn save_preferred_version(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_id: Uuid,
    version: Option<&PreferredVersion>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO track_preferences (user_id, item_id, version_label, version_file_id, version_remote, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE version_label = VALUES(version_label),
           version_file_id = VALUES(version_file_id), version_remote = VALUES(version_remote),
           updated_at = VALUES(updated_at)",
    )
    .bind(user_id)
    .bind(item_id)
    .bind(version.map(|v| v.label.as_str()))
    .bind(version.and_then(|v| v.file_id))
    .bind(version.and_then(|v| v.remote))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Movies and episodes of the user by state (`condition` is a fixed SQL fragment over `p`),
/// `since` = changed since the given moment.
async fn items_in_state(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    since: Option<OffsetDateTime>,
    condition: &'static str,
) -> sqlx::Result<Vec<(Uuid, OffsetDateTime)>> {
    let mut q = QueryBuilder::new(
        "SELECT p.media_item_id, p.updated_at FROM playback_state p
         JOIN media_items i ON i.id = p.media_item_id
         WHERE i.kind IN ('movie', 'episode') AND ",
    );
    q.push(condition)
        .push(" AND p.user_id = ")
        .push_bind(user_id);
    if let Some(since) = since {
        q.push(" AND p.updated_at >= ").push_bind(since);
    }
    q.push(" ORDER BY p.updated_at");
    q.build_query_as().fetch_all(db).await
}

/// Watched movies and episodes of the user (`since` = changed since the given moment).
pub async fn watched_items(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    since: Option<OffsetDateTime>,
) -> sqlx::Result<Vec<(Uuid, OffsetDateTime)>> {
    items_in_state(db, user_id, since, "p.watched = TRUE").await
}

/// Movies and episodes the user marked as unwatched (they were watched, now they are not),
/// `since` = changed since the given moment.
pub async fn unwatched_items(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    since: Option<OffsetDateTime>,
) -> sqlx::Result<Vec<(Uuid, OffsetDateTime)>> {
    items_in_state(
        db,
        user_id,
        since,
        "p.watched = FALSE AND p.watch_count > 0",
    )
    .await
}

/// Partially watched movies and episodes (position, unwatched), `since` = changed since the given moment.
pub async fn in_progress_items(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    since: Option<OffsetDateTime>,
) -> sqlx::Result<Vec<(Uuid, OffsetDateTime)>> {
    items_in_state(
        db,
        user_id,
        since,
        "p.watched = FALSE AND p.position_ms > 0",
    )
    .await
}

/// Playback position from another device or service (does not change watched state or track languages).
pub async fn set_position(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_id: Uuid,
    position_ms: i64,
    duration_ms: Option<i64>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO playback_state (user_id, media_item_id, position_ms, duration_ms, watched, watch_count,
           updated_at, last_played_at)
         VALUES (?, ?, ?, ?, FALSE, 0, ?, ?)
         ON DUPLICATE KEY UPDATE position_ms = VALUES(position_ms),
           duration_ms = COALESCE(VALUES(duration_ms), duration_ms),
           updated_at = VALUES(updated_at), last_played_at = VALUES(last_played_at)",
    )
    .bind(user_id)
    .bind(item_id)
    .bind(position_ms)
    .bind(duration_ms)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}
