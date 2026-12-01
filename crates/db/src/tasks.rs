//! History of scheduled task runs (`task_runs`).

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct TaskRunRow {
    pub id: Uuid,
    pub task_id: String,
    pub trigger_kind: String,
    pub status: String,
    pub message: Option<String>,
    pub result: Option<Json<Value>>,
    pub started_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
}

const COLUMNS: &str = "SELECT id, task_id, trigger_kind, status, message, result, started_at, finished_at FROM task_runs";

pub async fn start(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    task_id: &str,
    trigger_kind: &str,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO task_runs (id, task_id, trigger_kind, status, started_at) VALUES (?, ?, ?, 'running', ?)",
    )
    .bind(id)
    .bind(task_id)
    .bind(trigger_kind)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn finish(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    status: &str,
    message: &str,
    result: Option<&Value>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE task_runs SET status = ?, message = ?, result = ?, finished_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(message)
    .bind(result.map(Json))
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Runs interrupted by a server shutdown.
pub async fn fail_interrupted(
    db: impl MySqlExecutor<'_>,
    now: OffsetDateTime,
) -> sqlx::Result<u64> {
    let res = sqlx::query(
        "UPDATE task_runs SET status = 'failed', message = 'interrupted by server shutdown', finished_at = ?
         WHERE status = 'running'",
    )
    .bind(now)
    .execute(db)
    .await?;
    Ok(res.rows_affected())
}

/// Latest run of each task.
pub async fn latest(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<TaskRunRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{COLUMNS} r WHERE started_at = (SELECT MAX(started_at) FROM task_runs x WHERE x.task_id = r.task_id)"
    )))
    .fetch_all(db)
    .await
}

pub async fn history(
    db: impl MySqlExecutor<'_>,
    task_id: &str,
    limit: u32,
) -> sqlx::Result<Vec<TaskRunRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{COLUMNS} WHERE task_id = ? ORDER BY started_at DESC LIMIT ?"
    )))
    .bind(task_id)
    .bind(limit)
    .fetch_all(db)
    .await
}

pub async fn delete_older_than(
    db: impl MySqlExecutor<'_>,
    before: OffsetDateTime,
) -> sqlx::Result<u64> {
    let res = sqlx::query("DELETE FROM task_runs WHERE started_at < ? AND status <> 'running'")
        .bind(before)
        .execute(db)
        .await?;
    Ok(res.rows_affected())
}
