//! Summary numbers for the server overview (administration).

use sqlx::{FromRow, MySqlPool};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, Default, FromRow)]
pub struct LibraryCounts {
    pub movies: i64,
    pub series: i64,
    pub episodes: i64,
    pub files: i64,
    pub total_size: i64,
    pub hdr_files: i64,
    pub remote_files: i64,
    pub missing_files: i64,
}

pub async fn library(db: &MySqlPool) -> sqlx::Result<LibraryCounts> {
    let (movies, series, episodes): (i64, i64, i64) = sqlx::query_as(
        // SUM returns DECIMAL in MariaDB, so the counts are converted to an integer
        "SELECT CAST(COALESCE(SUM(kind = 'movie'), 0) AS SIGNED),
           CAST(COALESCE(SUM(kind = 'series'), 0) AS SIGNED),
           CAST(COALESCE(SUM(kind = 'episode'), 0) AS SIGNED) FROM media_items",
    )
    .fetch_one(db)
    .await?;
    let (files, total_size, hdr_files, remote_files, missing_files): (i64, i64, i64, i64, i64) =
        sqlx::query_as(
            "SELECT COUNT(*), CAST(COALESCE(SUM(COALESCE(plain_size, size)), 0) AS SIGNED),
               CAST(COALESCE(SUM(hdr_formats IS NOT NULL AND hdr_formats <> ''), 0) AS SIGNED),
               CAST(COALESCE(SUM(source_kind <> 'local'), 0) AS SIGNED),
               CAST(COALESCE(SUM(status <> 'ok'), 0) AS SIGNED)
             FROM media_files",
        )
        .fetch_one(db)
        .await?;
    Ok(LibraryCounts {
        movies,
        series,
        episodes,
        files,
        total_size,
        hdr_files,
        remote_files,
        missing_files,
    })
}

/// Number of versions by resolution class (`2160p`, `1080p`…, `NULL` = unknown).
pub async fn files_by_resolution(db: &MySqlPool) -> sqlx::Result<Vec<(Option<String>, i64)>> {
    sqlx::query_as(
        "SELECT resolution_class, COUNT(*) FROM media_files GROUP BY resolution_class
         ORDER BY COUNT(*) DESC",
    )
    .fetch_all(db)
    .await
}

/// Currently watching: progress reports within the last moment.
#[derive(Debug, Clone, FromRow)]
pub struct NowPlayingRow {
    pub user_id: Uuid,
    pub username: String,
    pub media_item_id: Uuid,
    pub media_file_id: Option<Uuid>,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    pub updated_at: OffsetDateTime,
}

pub async fn now_playing(
    db: &MySqlPool,
    since: OffsetDateTime,
) -> sqlx::Result<Vec<NowPlayingRow>> {
    sqlx::query_as(
        "SELECT p.user_id, u.username, p.media_item_id, p.media_file_id, p.position_ms,
           p.duration_ms, p.updated_at
         FROM playback_state p JOIN users u ON u.id = p.user_id
         WHERE p.updated_at >= ? ORDER BY p.updated_at DESC",
    )
    .bind(since)
    .fetch_all(db)
    .await
}

#[derive(Debug, Clone, Default, FromRow)]
pub struct ActivityCounts {
    pub users: i64,
    /// Users who have watched something since `since`.
    pub active_users: i64,
    /// Findings awaiting approval (excluding rejected).
    pub pending: i64,
    /// Jobs that have failed since `since`.
    pub failed_jobs: i64,
    pub running_jobs: i64,
}

pub async fn activity(db: &MySqlPool, since: OffsetDateTime) -> sqlx::Result<ActivityCounts> {
    sqlx::query_as(
        "SELECT
           (SELECT COUNT(*) FROM users WHERE NOT disabled) AS users,
           (SELECT COUNT(DISTINCT user_id) FROM playback_state WHERE updated_at >= ?) AS active_users,
           (SELECT COUNT(*) FROM pending_files WHERE NOT dismissed) AS pending,
           (SELECT COUNT(*) FROM jobs WHERE status = 'failed' AND updated_at >= ?) AS failed_jobs,
           (SELECT COUNT(*) FROM jobs WHERE status = 'running') AS running_jobs",
    )
    .bind(since)
    .bind(since)
    .fetch_one(db)
    .await
}

/// Most recently added movies and series.
pub async fn recently_added(db: &MySqlPool, limit: u32) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT id FROM media_items WHERE kind IN ('movie', 'series') ORDER BY created_at DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(db)
    .await
}

/// Failed job for the overview (what, when and why).
#[derive(Debug, Clone, FromRow)]
pub struct FailedJob {
    pub id: Uuid,
    pub kind: String,
    pub payload: sqlx::types::Json<serde_json::Value>,
    pub error: Option<String>,
    pub attempts: i32,
    pub updated_at: OffsetDateTime,
}

/// Jobs that failed since `since` (newest first).
pub async fn failed_jobs(
    db: &MySqlPool,
    since: OffsetDateTime,
    limit: u32,
) -> sqlx::Result<Vec<FailedJob>> {
    sqlx::query_as(
        "SELECT id, kind, payload, error, attempts, updated_at FROM jobs
         WHERE status = 'failed' AND updated_at >= ? ORDER BY updated_at DESC LIMIT ?",
    )
    .bind(since)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// Version that is missing or not available.
#[derive(Debug, Clone, FromRow)]
pub struct UnavailableFile {
    pub id: Uuid,
    pub media_item_id: Uuid,
    pub status: String,
    pub source_kind: String,
    pub root_name: Option<String>,
    pub rel_path: Option<String>,
    pub label: Option<String>,
}

/// Unavailable versions, optionally from a single storage only.
pub async fn unavailable_files(
    db: &MySqlPool,
    root: Option<Uuid>,
    limit: u32,
) -> sqlx::Result<Vec<UnavailableFile>> {
    sqlx::query_as(
        "SELECT f.id, f.media_item_id, CAST(f.status AS CHAR) AS status,
                CAST(f.source_kind AS CHAR) AS source_kind, r.name AS root_name, f.rel_path, f.label
         FROM media_files f LEFT JOIN storage_roots r ON r.id = f.root_id
         WHERE f.status <> 'ok' AND (? IS NULL OR f.root_id = ?)
         ORDER BY f.media_item_id LIMIT ?",
    )
    .bind(root)
    .bind(root)
    .bind(limit)
    .fetch_all(db)
    .await
}
