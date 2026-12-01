//! Key-value storage of extensions (`plugin_kv`), each extension in its own namespace.

use serde_json::Value;
use sqlx::MySqlExecutor;
use sqlx::types::Json;
use time::OffsetDateTime;

pub async fn get(
    db: impl MySqlExecutor<'_>,
    plugin_id: &str,
    key: &str,
) -> sqlx::Result<Option<Value>> {
    let row: Option<(Json<Value>,)> =
        sqlx::query_as("SELECT value FROM plugin_kv WHERE plugin_id = ? AND `key` = ?")
            .bind(plugin_id)
            .bind(key)
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(Json(v),)| v))
}

pub async fn set(
    db: impl MySqlExecutor<'_>,
    plugin_id: &str,
    key: &str,
    value: &Value,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO plugin_kv (plugin_id, `key`, value, updated_at) VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE value = VALUES(value), updated_at = VALUES(updated_at)",
    )
    .bind(plugin_id)
    .bind(key)
    .bind(Json(value))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, plugin_id: &str, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ? AND `key` = ?")
        .bind(plugin_id)
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}
