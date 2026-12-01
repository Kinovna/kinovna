//! Stream transform rules (server specification 5.24). The configuration is encrypted.

use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct RuleRow {
    pub id: Uuid,
    pub name: String,
    pub transform_id: String,
    pub scope: String,
    pub scope_value: Option<String>,
    pub auto_detect: bool,
    /// Encrypted JSON (`enc:v1:...`).
    pub config: Vec<u8>,
    pub priority: i32,
    pub enabled: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

const SELECT: &str =
    "SELECT id, name, transform_id, scope, scope_value, auto_detect, config, priority, enabled,
    created_at, updated_at FROM transform_rules";

pub async fn list(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<RuleRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} ORDER BY priority DESC, name"
    )))
    .fetch_all(db)
    .await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<RuleRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn insert(db: impl MySqlExecutor<'_>, r: &RuleRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO transform_rules (id, name, transform_id, scope, scope_value, auto_detect, config, priority,
         enabled, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.id)
    .bind(&r.name)
    .bind(&r.transform_id)
    .bind(&r.scope)
    .bind(&r.scope_value)
    .bind(r.auto_detect)
    .bind(&r.config)
    .bind(r.priority)
    .bind(r.enabled)
    .bind(r.created_at)
    .bind(r.updated_at)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn update(db: impl MySqlExecutor<'_>, r: &RuleRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE transform_rules SET name = ?, transform_id = ?, scope = ?, scope_value = ?, auto_detect = ?,
         config = ?, priority = ?, enabled = ?, updated_at = ? WHERE id = ?",
    )
    .bind(&r.name)
    .bind(&r.transform_id)
    .bind(&r.scope)
    .bind(&r.scope_value)
    .bind(r.auto_detect)
    .bind(&r.config)
    .bind(r.priority)
    .bind(r.enabled)
    .bind(r.updated_at)
    .bind(r.id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM transform_rules WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}
