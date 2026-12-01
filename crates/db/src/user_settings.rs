//! Per-user extension settings (`plugin.<id>.*`). Secret values are encrypted by the caller.

use serde_json::Value;
use sqlx::MySqlExecutor;
use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

/// Stored user values with the given key prefix.
pub async fn of_user(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    prefix: &str,
) -> sqlx::Result<Vec<(String, Value)>> {
    let rows: Vec<(String, Json<Value>)> = sqlx::query_as(
        "SELECT `key`, value FROM user_settings WHERE user_id = ? AND LEFT(`key`, ?) = ?",
    )
    .bind(user_id)
    .bind(prefix.chars().count() as i64)
    .bind(prefix)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|(k, Json(v))| (k, v)).collect())
}

pub async fn get(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    key: &str,
) -> sqlx::Result<Option<Value>> {
    let row: Option<(Json<Value>,)> =
        sqlx::query_as("SELECT value FROM user_settings WHERE user_id = ? AND `key` = ?")
            .bind(user_id)
            .bind(key)
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(Json(v),)| v))
}

pub async fn upsert(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    key: &str,
    value: &Value,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO user_settings (user_id, `key`, value, updated_at) VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE value = VALUES(value), updated_at = VALUES(updated_at)",
    )
    .bind(user_id)
    .bind(key)
    .bind(Json(value))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, user_id: Uuid, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM user_settings WHERE user_id = ? AND `key` = ?")
        .bind(user_id)
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

/// Users with a filled-in key.
pub async fn users_with(db: impl MySqlExecutor<'_>, key: &str) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar("SELECT user_id FROM user_settings WHERE `key` = ?")
        .bind(key)
        .fetch_all(db)
        .await
}

/// All key values (re-encryption on key rotation).
pub async fn all_with_keys(
    db: impl MySqlExecutor<'_>,
    keys: &[&str],
) -> sqlx::Result<Vec<(Uuid, String, Value)>> {
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut q =
        sqlx::QueryBuilder::new("SELECT user_id, `key`, value FROM user_settings WHERE `key` IN (");
    let mut sep = q.separated(", ");
    for key in keys {
        sep.push_bind(*key);
    }
    q.push(")");
    let rows: Vec<(Uuid, String, Json<Value>)> = q.build_query_as().fetch_all(db).await?;
    Ok(rows.into_iter().map(|(u, k, Json(v))| (u, k, v)).collect())
}
