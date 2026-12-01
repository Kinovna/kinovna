//! Installed plugins.

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;

#[derive(Debug, Clone, FromRow)]
pub struct PluginRow {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub homepage: String,
    pub executable: String,
    pub source: String,
    pub catalog_url: Option<String>,
    pub sha256: String,
    pub permissions: Json<Value>,
    pub enabled: bool,
    /// Update automatically from the catalog.
    pub auto_update: bool,
    pub last_error: Option<String>,
    pub installed_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

impl PluginRow {
    pub fn permissions(&self) -> Vec<String> {
        serde_json::from_value(self.permissions.0.clone()).unwrap_or_default()
    }
}

const COLUMNS: &str =
    "SELECT id, name, version, description, author, homepage, executable, source, catalog_url,
    sha256, permissions, enabled, auto_update, last_error, installed_at, updated_at FROM plugins";

pub async fn list(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<PluginRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{COLUMNS} ORDER BY name")))
        .fetch_all(db)
        .await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: &str) -> sqlx::Result<Option<PluginRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{COLUMNS} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// New installation or new version (keeps `installed_at`).
pub async fn upsert(db: impl MySqlExecutor<'_>, p: &PluginRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO plugins (id, name, version, description, author, homepage, executable, source, catalog_url,
           sha256, permissions, enabled, auto_update, last_error, installed_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE name = VALUES(name), version = VALUES(version), description = VALUES(description),
           author = VALUES(author), homepage = VALUES(homepage), executable = VALUES(executable),
           source = VALUES(source), catalog_url = VALUES(catalog_url), sha256 = VALUES(sha256),
           permissions = VALUES(permissions), enabled = VALUES(enabled), last_error = VALUES(last_error),
           updated_at = VALUES(updated_at)",
    )
    .bind(&p.id)
    .bind(&p.name)
    .bind(&p.version)
    .bind(&p.description)
    .bind(&p.author)
    .bind(&p.homepage)
    .bind(&p.executable)
    .bind(&p.source)
    .bind(&p.catalog_url)
    .bind(&p.sha256)
    .bind(&p.permissions)
    .bind(p.enabled)
    .bind(p.auto_update)
    .bind(&p.last_error)
    .bind(p.installed_at)
    .bind(p.updated_at)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_enabled(
    db: impl MySqlExecutor<'_>,
    id: &str,
    enabled: bool,
) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE plugins SET enabled = ?, updated_at = ? WHERE id = ?")
        .bind(enabled)
        .bind(OffsetDateTime::now_utc())
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_auto_update(
    db: impl MySqlExecutor<'_>,
    id: &str,
    auto_update: bool,
) -> sqlx::Result<bool> {
    let res = sqlx::query("UPDATE plugins SET auto_update = ? WHERE id = ?")
        .bind(auto_update)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_error(
    db: impl MySqlExecutor<'_>,
    id: &str,
    error: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE plugins SET last_error = ? WHERE id = ?")
        .bind(error)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM plugins WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Deletes plugin data (storage and user settings) on uninstall with cleanup.
pub async fn purge_data(db: impl MySqlExecutor<'_> + Copy, id: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM plugin_kv WHERE plugin_id = ?")
        .bind(id)
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM user_settings WHERE LEFT(`key`, ?) = ?")
        .bind(format!("plugin.{id}.").len() as i64)
        .bind(format!("plugin.{id}."))
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM settings WHERE LEFT(`key`, ?) = ?")
        .bind(format!("plugin.{id}.").len() as i64)
        .bind(format!("plugin.{id}."))
        .execute(db)
        .await?;
    Ok(())
}
