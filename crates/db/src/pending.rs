//! Queue of findings awaiting approval (`pending_files`) from the optional root scan.

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{AssertSqlSafe, FromRow, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct PendingRow {
    pub id: Uuid,
    pub root_id: Uuid,
    pub rel_path: String,
    pub size: i64,
    pub detected_at: OffsetDateTime,
    pub parsed: Option<Json<Value>>,
    pub suggested_tmdb: Option<Json<Value>>,
    pub dismissed: bool,
    /// Library file that was most likely moved here (relink suggestion).
    pub moved_file_id: Option<Uuid>,
}

const COLUMNS: &str = "SELECT id, root_id, rel_path, size, detected_at, parsed, suggested_tmdb, dismissed, moved_file_id
    FROM pending_files";

pub struct NewPending<'a> {
    pub id: Uuid,
    pub root_id: Uuid,
    pub rel_path: &'a str,
    pub size: i64,
    pub detected_at: OffsetDateTime,
    pub parsed: Option<&'a Value>,
    pub suggested_tmdb: Option<&'a Value>,
    pub moved_file_id: Option<Uuid>,
}

pub async fn insert(db: impl MySqlExecutor<'_>, p: &NewPending<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO pending_files (id, root_id, rel_path, size, detected_at, parsed, suggested_tmdb, moved_file_id)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(p.id)
    .bind(p.root_id)
    .bind(p.rel_path)
    .bind(p.size)
    .bind(p.detected_at)
    .bind(p.parsed.map(Json))
    .bind(p.suggested_tmdb.map(Json))
    .bind(p.moved_file_id)
    .execute(db)
    .await?;
    Ok(())
}

/// Findings (rejected ones excluded by default), newest first.
pub async fn list(
    db: impl MySqlExecutor<'_>,
    root_id: Option<Uuid>,
    include_dismissed: bool,
) -> sqlx::Result<Vec<PendingRow>> {
    let mut q = QueryBuilder::new(COLUMNS);
    q.push(" WHERE 1 = 1");
    if let Some(root_id) = root_id {
        q.push(" AND root_id = ").push_bind(root_id);
    }
    if !include_dismissed {
        q.push(" AND NOT dismissed");
    }
    q.push(" ORDER BY detected_at DESC, rel_path");
    q.build_query_as().fetch_all(db).await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<PendingRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{COLUMNS} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// `(id, rel_path)` of all findings of a root including rejected ones.
/// Finding in the queue (for the scan): path, rejection and relink suggestion.
#[derive(Debug, Clone, FromRow)]
pub struct QueuedPath {
    pub id: Uuid,
    pub rel_path: String,
    pub dismissed: bool,
    pub moved_file_id: Option<Uuid>,
}

pub async fn paths_of_root(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
) -> sqlx::Result<Vec<QueuedPath>> {
    sqlx::query_as(
        "SELECT id, rel_path, dismissed, moved_file_id FROM pending_files WHERE root_id = ?",
    )
    .bind(root_id)
    .fetch_all(db)
    .await
}

/// Title suggestion for a finding (re-recognition).
pub async fn set_suggestion(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    suggestion: &Value,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE pending_files SET suggested_tmdb = ? WHERE id = ?")
        .bind(Json(suggestion))
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_dismissed(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    dismissed: bool,
) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE pending_files SET dismissed = ? WHERE id = ?")
        .bind(dismissed)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn delete_ids(db: impl MySqlExecutor<'_>, ids: &[Uuid]) -> sqlx::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut q = QueryBuilder::new("DELETE FROM pending_files WHERE id IN (");
    let mut sep = q.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build().execute(db).await?;
    Ok(())
}

/// A file added to the library should no longer be in the queue.
pub async fn delete_path(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    rel_path: &str,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM pending_files WHERE root_id = ? AND rel_path = ?")
        .bind(root_id)
        .bind(rel_path)
        .execute(db)
        .await?;
    Ok(())
}

/// Findings of the given size (candidates for a moved file).
pub async fn with_size(db: impl MySqlExecutor<'_>, size: i64) -> sqlx::Result<Vec<PendingRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{COLUMNS} WHERE size = ? AND dismissed = FALSE"
    )))
    .bind(size)
    .fetch_all(db)
    .await
}

pub async fn set_moved(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    file_id: Option<Uuid>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE pending_files SET moved_file_id = ? WHERE id = ?")
        .bind(file_id)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn exists(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    rel_path: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM pending_files WHERE root_id = ? AND rel_path = ?",
    )
    .bind(root_id)
    .bind(rel_path)
    .fetch_one(db)
    .await
    .map(|n| n > 0)
}
