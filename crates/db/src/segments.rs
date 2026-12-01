//! Media segments (intro, recap, end credits…) from plugins.

use sqlx::{FromRow, MySqlConnection, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow, PartialEq, Eq)]
pub struct SegmentRow {
    /// `intro`, `recap`, `credits`, `preview`, `commercial`
    pub kind: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub source: String,
}

/// File segments sorted by start.
pub async fn of_file(db: impl MySqlExecutor<'_>, file_id: Uuid) -> sqlx::Result<Vec<SegmentRow>> {
    sqlx::query_as(
        "SELECT kind, start_ms, end_ms, source FROM media_segments
         WHERE media_file_id = ? ORDER BY start_ms, kind",
    )
    .bind(file_id)
    .fetch_all(db)
    .await
}

/// Replaces the file segments from source `source` and records that the source has processed it.
pub async fn replace(
    conn: &mut MySqlConnection,
    file_id: Uuid,
    source: &str,
    segments: &[(String, i64, i64)],
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM media_segments WHERE media_file_id = ? AND source = ?")
        .bind(file_id)
        .bind(source)
        .execute(&mut *conn)
        .await?;
    if !segments.is_empty() {
        let mut q = QueryBuilder::new(
            "INSERT INTO media_segments (id, media_file_id, kind, start_ms, end_ms, source, created_at) ",
        );
        q.push_values(segments, |mut b, (kind, start, end)| {
            b.push_bind(Uuid::now_v7())
                .push_bind(file_id)
                .push_bind(kind)
                .push_bind(start)
                .push_bind(end)
                .push_bind(source)
                .push_bind(now);
        });
        q.build().execute(&mut *conn).await?;
    }
    sqlx::query(
        "INSERT INTO media_segment_scans (media_file_id, source, scanned_at) VALUES (?, ?, ?)
         ON DUPLICATE KEY UPDATE scanned_at = VALUES(scanned_at)",
    )
    .bind(file_id)
    .bind(source)
    .bind(now)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// File to analyze: (file, item, root, relative path, duration).
#[derive(Debug, Clone, FromRow)]
pub struct PendingFile {
    pub file_id: Uuid,
    pub media_item_id: Uuid,
    pub mount_path: String,
    pub rel_path: String,
    pub duration_ms: Option<i64>,
}

/// Local files (available, in an active root) that source `source` has not processed yet,
/// paged by file ID.
pub async fn unscanned(
    db: impl MySqlExecutor<'_>,
    source: &str,
    after: Option<Uuid>,
    limit: u32,
) -> sqlx::Result<Vec<PendingFile>> {
    sqlx::query_as(
        "SELECT f.id AS file_id, f.media_item_id, r.mount_path, f.rel_path, f.duration_ms
         FROM media_files f JOIN storage_roots r ON r.id = f.root_id
         WHERE f.source_kind = 'local' AND f.status = 'ok' AND r.active AND f.rel_path IS NOT NULL
           AND (? IS NULL OR f.id > ?)
           AND NOT EXISTS (SELECT 1 FROM media_segment_scans s WHERE s.media_file_id = f.id AND s.source = ?)
         ORDER BY f.id LIMIT ?",
    )
    .bind(after)
    .bind(after)
    .bind(source)
    .bind(limit)
    .fetch_all(db)
    .await
}
