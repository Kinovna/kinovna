//! Devices, refresh tokens and pairing codes.

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{AssertSqlSafe, FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct DeviceRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub platform: String,
    pub app_version: Option<String>,
    pub created_at: Option<OffsetDateTime>,
    /// How the device was created (`login`, `pairing`, `setup`, `impersonation`).
    pub origin: Option<String>,
    pub last_seen_at: Option<OffsetDateTime>,
    /// Client address at the last token issue.
    pub last_ip: Option<String>,
    /// The device has a valid (not revoked, not expired) refresh token.
    pub signed_in: bool,
}

const COLUMNS: &str = "id, user_id, name, platform, app_version, created_at, origin, last_seen_at, last_ip,      EXISTS(SELECT 1 FROM refresh_tokens t WHERE t.device_id = devices.id      AND t.revoked_at IS NULL AND t.expires_at > UTC_TIMESTAMP(6)) AS signed_in";

pub struct NewDevice<'a> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: &'a str,
    pub platform: &'a str,
    pub app_version: Option<&'a str>,
    pub origin: &'a str,
    pub now: OffsetDateTime,
}

pub async fn insert(db: impl MySqlExecutor<'_>, d: &NewDevice<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO devices (id, user_id, name, platform, app_version, created_at, origin, last_seen_at)          VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(d.id)
    .bind(d.user_id)
    .bind(d.name)
    .bind(d.platform)
    .bind(d.app_version)
    .bind(d.now)
    .bind(d.origin)
    .bind(d.now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<DeviceRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM devices WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Devices of a user, or of all users (`None`).
pub async fn list(
    db: impl MySqlExecutor<'_>,
    user_id: Option<Uuid>,
) -> sqlx::Result<Vec<DeviceRow>> {
    match user_id {
        Some(user_id) => {
            sqlx::query_as(AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM devices WHERE user_id = ? ORDER BY last_seen_at DESC"
            )))
            .bind(user_id)
            .fetch_all(db)
            .await
        }
        None => {
            sqlx::query_as(AssertSqlSafe(format!(
                "SELECT {COLUMNS} FROM devices ORDER BY last_seen_at DESC"
            )))
            .fetch_all(db)
            .await
        }
    }
}

pub async fn touch(db: impl MySqlExecutor<'_>, id: Uuid, now: OffsetDateTime) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET last_seen_at = ? WHERE id = ?")
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// App version reported by the device (changes after a client update).
pub async fn set_app_version(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    version: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET app_version = ? WHERE id = ? AND NOT (app_version <=> ?)")
        .bind(version)
        .bind(id)
        .bind(version)
        .execute(db)
        .await?;
    Ok(())
}

/// Capability profile stored on the device (`None` = the platform default profile).
pub async fn capabilities(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<Value>> {
    let row: Option<(Option<Json<Value>>,)> =
        sqlx::query_as("SELECT capabilities FROM devices WHERE id = ?")
            .bind(id)
            .fetch_optional(db)
            .await?;
    Ok(row.and_then(|(c,)| c).map(|c| c.0))
}

pub async fn set_capabilities(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    capabilities: Option<&Value>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET capabilities = ? WHERE id = ?")
        .bind(capabilities.map(Json))
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Reassigns the device to another user (account profile switch).
pub async fn set_user(db: impl MySqlExecutor<'_>, id: Uuid, user_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET user_id = ? WHERE id = ?")
        .bind(user_id)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Client address of the device (at login and token refresh).
pub async fn set_ip(db: impl MySqlExecutor<'_>, id: Uuid, ip: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE devices SET last_ip = ? WHERE id = ?")
        .bind(ip)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Deletes (logs out) the devices of users `user_ids`, or of all (`None`), except `except`.
/// Returns the number deleted.
pub async fn delete_all(
    db: impl MySqlExecutor<'_>,
    user_ids: Option<&[Uuid]>,
    except: Option<Uuid>,
) -> sqlx::Result<u64> {
    let mut query = sqlx::QueryBuilder::<sqlx::MySql>::new("DELETE FROM devices WHERE 1 = 1");
    if let Some(ids) = user_ids {
        if ids.is_empty() {
            return Ok(0);
        }
        query.push(" AND user_id IN (");
        let mut list = query.separated(", ");
        for id in ids {
            list.push_bind(*id);
        }
        query.push(")");
    }
    if let Some(except) = except {
        query.push(" AND id <> ").push_bind(except);
    }
    Ok(query.build().execute(db).await?.rows_affected())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM devices WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

// --- refresh tokens ---

#[derive(Debug, Clone, FromRow)]
pub struct RefreshTokenRow {
    pub id: Uuid,
    pub device_id: Uuid,
    pub expires_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
}

pub async fn insert_refresh_token(
    db: impl MySqlExecutor<'_>,
    device_id: Uuid,
    token_hash: &[u8; 32],
    expires_at: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO refresh_tokens (id, device_id, token_hash, expires_at) VALUES (?, ?, ?, ?)",
    )
    .bind(Uuid::now_v7())
    .bind(device_id)
    .bind(&token_hash[..])
    .bind(expires_at)
    .execute(db)
    .await?;
    Ok(())
}

/// Finds a token by hash and locks the row (rotation in a transaction).
pub async fn find_refresh_token_for_update(
    db: impl MySqlExecutor<'_>,
    token_hash: &[u8; 32],
) -> sqlx::Result<Option<RefreshTokenRow>> {
    sqlx::query_as(
        "SELECT id, device_id, expires_at, revoked_at FROM refresh_tokens WHERE token_hash = ? FOR UPDATE",
    )
    .bind(&token_hash[..])
    .fetch_optional(db)
    .await
}

pub async fn revoke_refresh_token(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked_at = ? WHERE id = ? AND revoked_at IS NULL")
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Does the device still have a valid refresh token (i.e. is it not logged out)?
pub async fn has_active_token(
    db: impl MySqlExecutor<'_>,
    device_id: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM refresh_tokens WHERE device_id = ? AND revoked_at IS NULL AND expires_at > ?)",
    )
    .bind(device_id)
    .bind(now)
    .fetch_one(db)
    .await
}

pub async fn revoke_device_tokens(
    db: impl MySqlExecutor<'_>,
    device_id: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = ? WHERE device_id = ? AND revoked_at IS NULL",
    )
    .bind(now)
    .bind(device_id)
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes the device refresh tokens (a new pairing pickup). Unlike revocation, their
/// later use does not trigger the abuse protection (logout of the whole device).
pub async fn delete_device_tokens(db: impl MySqlExecutor<'_>, device_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM refresh_tokens WHERE device_id = ?")
        .bind(device_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn revoke_user_tokens(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE refresh_tokens t JOIN devices d ON d.id = t.device_id
         SET t.revoked_at = ? WHERE d.user_id = ? AND t.revoked_at IS NULL",
    )
    .bind(now)
    .bind(user_id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn revoke_all_tokens(
    db: impl MySqlExecutor<'_>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE refresh_tokens SET revoked_at = ? WHERE revoked_at IS NULL")
        .bind(now)
        .execute(db)
        .await?;
    Ok(())
}

// --- pairing codes ---

#[derive(Debug, Clone, FromRow)]
pub struct PairingRow {
    pub code: String,
    pub device_name: String,
    pub platform: String,
    pub approved_by: Option<Uuid>,
    pub device_id: Option<Uuid>,
    pub expires_at: OffsetDateTime,
}

pub async fn insert_pairing(
    db: impl MySqlExecutor<'_>,
    code: &str,
    device_name: &str,
    platform: &str,
    expires_at: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO pairing_codes (code, device_name, platform, expires_at) VALUES (?, ?, ?, ?)",
    )
    .bind(code)
    .bind(device_name)
    .bind(platform)
    .bind(expires_at)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn get_pairing_for_update(
    db: impl MySqlExecutor<'_>,
    code: &str,
) -> sqlx::Result<Option<PairingRow>> {
    sqlx::query_as(
        "SELECT code, device_name, platform, approved_by, device_id, expires_at FROM pairing_codes WHERE code = ? FOR UPDATE",
    )
    .bind(code)
    .fetch_optional(db)
    .await
}

/// Approval of a code by a user. The device is created only when the tokens are collected (`collect_pairing`),
/// so a TV that never came for them does not leave an empty device in the list. The validity is
/// extended to at least `collect_until`, so that a code approved at the last moment can still be collected by the TV.
pub async fn approve_pairing(
    db: impl MySqlExecutor<'_>,
    code: &str,
    user_id: Uuid,
    collect_until: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE pairing_codes SET approved_by = ?, expires_at = GREATEST(expires_at, ?) WHERE code = ?",
    )
    .bind(user_id)
    .bind(collect_until)
    .bind(code)
    .execute(db)
    .await?;
    Ok(())
}

/// The TV collected the tokens for device `device_id`. The code stays valid until `retry_until` for
/// a repeated request (the response got lost on the way); then `delete_expired_pairings` deletes it.
pub async fn collect_pairing(
    db: impl MySqlExecutor<'_>,
    code: &str,
    device_id: Uuid,
    retry_until: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE pairing_codes SET device_id = ?, expires_at = ? WHERE code = ?")
        .bind(device_id)
        .bind(retry_until)
        .bind(code)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete_pairing(db: impl MySqlExecutor<'_>, code: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM pairing_codes WHERE code = ?")
        .bind(code)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete_expired_pairings(
    db: impl MySqlExecutor<'_>,
    now: OffsetDateTime,
) -> sqlx::Result<u64> {
    let res = sqlx::query("DELETE FROM pairing_codes WHERE expires_at < ?")
        .bind(now)
        .execute(db)
        .await?;
    Ok(res.rows_affected())
}

/// Logs out all devices of the user except `keep_device` (password change).
pub async fn revoke_user_tokens_except(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    keep_device: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE refresh_tokens t JOIN devices d ON d.id = t.device_id
         SET t.revoked_at = ? WHERE d.user_id = ? AND d.id <> ? AND t.revoked_at IS NULL",
    )
    .bind(now)
    .bind(user_id)
    .bind(keep_device)
    .execute(db)
    .await?;
    Ok(())
}
