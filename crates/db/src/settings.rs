//! Settings, change audit and encrypted values.

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

pub async fn load_all(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<(String, Value)>> {
    let rows: Vec<(String, Json<Value>)> = sqlx::query_as("SELECT `key`, value FROM settings")
        .fetch_all(db)
        .await?;
    Ok(rows.into_iter().map(|(k, Json(v))| (k, v)).collect())
}

/// Stored value with a row lock.
pub async fn get_for_update(db: impl MySqlExecutor<'_>, key: &str) -> sqlx::Result<Option<Value>> {
    let row: Option<(Json<Value>,)> =
        sqlx::query_as("SELECT value FROM settings WHERE `key` = ? FOR UPDATE")
            .bind(key)
            .fetch_optional(db)
            .await?;
    Ok(row.map(|(Json(v),)| v))
}

pub async fn upsert(
    db: impl MySqlExecutor<'_>,
    key: &str,
    value: &Value,
    user_id: Option<Uuid>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO settings (`key`, value, updated_at, updated_by) VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE value = VALUES(value), updated_at = VALUES(updated_at), updated_by = VALUES(updated_by)",
    )
    .bind(key)
    .bind(Json(value))
    .bind(now)
    .bind(user_id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, key: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM settings WHERE `key` = ?")
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn insert_audit(
    db: impl MySqlExecutor<'_>,
    key: &str,
    old_value: Option<&Value>,
    new_value: Option<&Value>,
    user_id: Option<Uuid>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO settings_audit (id, `key`, old_value, new_value, changed_by, changed_at) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7())
    .bind(key)
    .bind(old_value.map(Json))
    .bind(new_value.map(Json))
    .bind(user_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Debug, Clone, FromRow)]
pub struct AuditRow {
    pub id: Uuid,
    pub key: String,
    pub old_value: Option<Json<Value>>,
    pub new_value: Option<Json<Value>>,
    pub changed_by: Option<Uuid>,
    pub changed_by_name: Option<String>,
    pub changed_at: OffsetDateTime,
}

/// Change history from the newest. `before` = ID of the last record of the previous page (UUID v7 is time-ordered).
pub async fn list_audit(
    db: impl MySqlExecutor<'_>,
    before: Option<Uuid>,
    limit: u32,
) -> sqlx::Result<Vec<AuditRow>> {
    sqlx::query_as(
        "SELECT a.id, a.`key`, a.old_value, a.new_value, a.changed_by, u.username AS changed_by_name, a.changed_at
         FROM settings_audit a LEFT JOIN users u ON u.id = a.changed_by
         WHERE (? IS NULL OR a.id < ?)
         ORDER BY a.id DESC LIMIT ?",
    )
    .bind(before)
    .bind(before)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// Binary columns with an encrypted value (`enc:v1:...`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptedColumn {
    /// HTTP source headers.
    HttpHeaders,
    /// Per-file transform configuration.
    FileTransformConfig,
    /// Transform rule configuration.
    RuleConfig,
}

impl EncryptedColumn {
    pub const ALL: [Self; 3] = [
        Self::HttpHeaders,
        Self::FileTransformConfig,
        Self::RuleConfig,
    ];

    fn table_column(self) -> (&'static str, &'static str) {
        match self {
            Self::HttpHeaders => ("media_files", "http_headers"),
            Self::FileTransformConfig => ("media_files", "transform_config"),
            Self::RuleConfig => ("transform_rules", "config"),
        }
    }
}

/// Encrypted values that need re-encrypting on AES key rotation.
#[derive(Debug, Clone)]
pub enum EncryptedValue {
    /// Secret setting: a JSON string with the encrypted text.
    Setting { key: String, ciphertext: String },
    /// Value in the binary column of row `id`.
    Column {
        column: EncryptedColumn,
        id: Uuid,
        ciphertext: String,
    },
}

impl EncryptedValue {
    pub fn ciphertext(&self) -> &str {
        match self {
            Self::Setting { ciphertext, .. } | Self::Column { ciphertext, .. } => ciphertext,
        }
    }

    pub fn with_ciphertext(self, ciphertext: String) -> Self {
        match self {
            Self::Setting { key, .. } => Self::Setting { key, ciphertext },
            Self::Column { column, id, .. } => Self::Column {
                column,
                id,
                ciphertext,
            },
        }
    }
}

pub async fn load_encrypted(
    db: &mut sqlx::MySqlConnection,
    secret_keys: &[&str],
) -> sqlx::Result<Vec<EncryptedValue>> {
    let mut out = Vec::new();
    for key in secret_keys {
        if let Some(Value::String(ciphertext)) = get_for_update(&mut *db, key).await? {
            out.push(EncryptedValue::Setting {
                key: (*key).to_owned(),
                ciphertext,
            });
        }
    }
    for column in EncryptedColumn::ALL {
        let (table, col) = column.table_column();
        let rows: Vec<(Uuid, Vec<u8>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT id, {col} FROM {table} WHERE {col} IS NOT NULL FOR UPDATE"
        )))
        .fetch_all(&mut *db)
        .await?;
        for (id, bytes) in rows {
            out.push(EncryptedValue::Column {
                column,
                id,
                ciphertext: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
    }
    Ok(out)
}

pub async fn store_encrypted(
    db: &mut sqlx::MySqlConnection,
    value: &EncryptedValue,
) -> sqlx::Result<()> {
    match value {
        EncryptedValue::Setting { key, ciphertext } => {
            sqlx::query("UPDATE settings SET value = ? WHERE `key` = ?")
                .bind(Json(Value::String(ciphertext.clone())))
                .bind(key)
                .execute(db)
                .await?;
        }
        EncryptedValue::Column {
            column,
            id,
            ciphertext,
        } => {
            let (table, col) = column.table_column();
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE {table} SET {col} = ? WHERE id = ?"
            )))
            .bind(ciphertext.as_bytes())
            .bind(id)
            .execute(db)
            .await?;
        }
    }
    Ok(())
}
