//! Persistent job queue (server specification 5.18).

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor, MySqlPool, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct JobRow {
    pub id: Uuid,
    pub kind: String,
    pub payload: Json<Value>,
    pub status: String,
    pub attempts: i32,
    pub max_attempts: i32,
    pub run_after: OffsetDateTime,
    pub progress: Option<f64>,
    pub error: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

const COLUMNS: &str =
    "SELECT id, kind, payload, status, attempts, max_attempts, run_after, progress, error,
    created_at, updated_at FROM jobs";

/// Enqueues a job.
pub async fn enqueue(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    payload: &Value,
    now: OffsetDateTime,
) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO jobs (id, kind, payload, status, run_after, created_at, updated_at) VALUES (?, ?, ?, 'queued', ?, ?, ?)",
    )
    .bind(id)
    .bind(kind)
    .bind(Json(payload))
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    Ok(id)
}

/// Is a job of the same kind with the same payload already queued (or running)?
pub async fn is_pending(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    payload: &Value,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        // the payload is always stored with the same serialization, comparing the text is enough (MariaDB 10.5 has no JSON_EQUALS)
        "SELECT EXISTS(SELECT 1 FROM jobs WHERE kind = ? AND status IN ('queued', 'running')
         AND payload = ?)",
    )
    .bind(kind)
    .bind(Json(payload))
    .fetch_one(db)
    .await
}

/// Takes the oldest ready job of one of `kinds` and marks it as running.
/// MariaDB 10.5 has no `SKIP LOCKED`; races are resolved by a conditional `UPDATE` (one worker wins).
pub async fn claim(
    db: &MySqlPool,
    kinds: &[&str],
    now: OffsetDateTime,
) -> sqlx::Result<Option<JobRow>> {
    if kinds.is_empty() {
        return Ok(None);
    }
    let mut q = QueryBuilder::new(COLUMNS);
    q.push(" WHERE status = 'queued' AND run_after <= ")
        .push_bind(now)
        .push(" AND kind IN (");
    let mut sep = q.separated(", ");
    for kind in kinds {
        sep.push_bind(kind.to_string());
    }
    q.push(") ORDER BY run_after, created_at LIMIT 5");
    let candidates: Vec<JobRow> = q.build_query_as().fetch_all(db).await?;
    for mut job in candidates {
        let res = sqlx::query(
            "UPDATE jobs SET status = 'running', attempts = attempts + 1, updated_at = ?
             WHERE id = ? AND status = 'queued'",
        )
        .bind(now)
        .bind(job.id)
        .execute(db)
        .await?;
        if res.rows_affected() == 1 {
            job.status = "running".into();
            job.attempts += 1;
            return Ok(Some(job));
        }
    }
    Ok(None)
}

pub async fn finish(db: impl MySqlExecutor<'_>, id: Uuid, now: OffsetDateTime) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE jobs SET status = 'done', progress = 1, error = NULL, updated_at = ? WHERE id = ?",
    )
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Job failure: `retry_at` = new attempt, `None` = definitively `failed`.
pub async fn fail(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    error: &str,
    retry_at: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    let (status, run_after) = match retry_at {
        Some(at) => ("queued", at),
        None => ("failed", now),
    };
    sqlx::query(
        "UPDATE jobs SET status = ?, run_after = ?, error = ?, updated_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(run_after)
    .bind(error)
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Jobs interrupted by a server shutdown go back to the queue.
pub async fn requeue_running(db: impl MySqlExecutor<'_>, now: OffsetDateTime) -> sqlx::Result<u64> {
    let res =
        sqlx::query("UPDATE jobs SET status = 'queued', updated_at = ? WHERE status = 'running'")
            .bind(now)
            .execute(db)
            .await?;
    Ok(res.rows_affected())
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<JobRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{COLUMNS} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Latest jobs (optionally only in one state).
pub async fn list(
    db: impl MySqlExecutor<'_>,
    status: Option<&str>,
    limit: u32,
) -> sqlx::Result<Vec<JobRow>> {
    let mut q = QueryBuilder::new(COLUMNS);
    if let Some(status) = status {
        q.push(" WHERE status = ").push_bind(status.to_owned());
    }
    q.push(" ORDER BY created_at DESC LIMIT ").push_bind(limit);
    q.build_query_as().fetch_all(db).await
}

/// Manual intervention: re-enqueue (`retry`) or cancel (`cancel`) a waiting job.
pub async fn set_status(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    from: &[&str],
    to: &str,
    now: OffsetDateTime,
) -> sqlx::Result<bool> {
    let mut q = QueryBuilder::new("UPDATE jobs SET status = ");
    q.push_bind(to.to_owned())
        .push(", run_after = ")
        .push_bind(now)
        .push(", updated_at = ")
        .push_bind(now);
    if to == "queued" {
        q.push(", attempts = 0, error = NULL");
    }
    q.push(" WHERE id = ")
        .push_bind(id)
        .push(" AND status IN (");
    let mut sep = q.separated(", ");
    for s in from {
        sep.push_bind(s.to_string());
    }
    q.push(")");
    Ok(q.build().execute(db).await?.rows_affected() > 0)
}

/// Cleanup: finished and cancelled jobs older than `done_before`, failed ones older than `failed_before`.
pub async fn delete_finished(
    db: impl MySqlExecutor<'_>,
    done_before: OffsetDateTime,
    failed_before: OffsetDateTime,
) -> sqlx::Result<u64> {
    let res = sqlx::query(
        "DELETE FROM jobs WHERE (status IN ('done', 'cancelled') AND updated_at < ?)
           OR (status = 'failed' AND updated_at < ?)",
    )
    .bind(done_before)
    .bind(failed_before)
    .execute(db)
    .await?;
    Ok(res.rows_affected())
}

/// Job state (check whether a batch has finished).
pub async fn statuses(
    db: impl MySqlExecutor<'_>,
    ids: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, String)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new("SELECT id, status FROM jobs WHERE id IN (");
    let mut sep = q.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

pub async fn set_progress(db: impl MySqlExecutor<'_>, id: Uuid, progress: f64) -> sqlx::Result<()> {
    sqlx::query("UPDATE jobs SET progress = ? WHERE id = ?")
        .bind(progress)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}
