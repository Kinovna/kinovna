//! Users.

use sqlx::{AssertSqlSafe, FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct UserRow {
    pub id: Uuid,
    /// Account the profile belongs to (`None` = the main user of the account).
    pub owner_id: Option<Uuid>,
    pub username: String,
    /// Profile name (optional for the main user, otherwise `username`).
    pub display_name: Option<String>,
    /// Profile avatar color (`#rrggbb`).
    pub avatar_color: Option<String>,
    /// Token of the profile picture (`images/avatars/<token>.webp`), `None` = the color circle.
    pub avatar_image: Option<String>,
    pub password_hash: String,
    pub role: String,
    pub created_at: OffsetDateTime,
    pub disabled: bool,
    /// Registered by itself and waiting for an administrator's approval (also `disabled`).
    pub approval_pending: bool,
    /// Access until (subscription expiry); `None` = no restriction. Profiles take the account value.
    pub access_until: Option<OffsetDateTime>,
    /// Library pages per minute; `None` = the general limit, 0 = no limits.
    pub list_rate_limit: Option<u16>,
    /// Videos playing at once; `None` = the general limit, 0 = unlimited.
    pub max_streams: Option<u16>,
    /// Interface and metadata language (`None` = the server default language).
    pub language: Option<String>,
}

const COLUMNS: &str = "id, owner_id, username, display_name, avatar_color, avatar_image, password_hash, role, created_at, disabled, approval_pending, access_until, list_rate_limit, max_streams, language";

pub async fn count(db: impl MySqlExecutor<'_>) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(db)
        .await
}

/// Number of users with a scope lock (first-run wizard in a transaction).
pub async fn count_for_update(db: impl MySqlExecutor<'_>) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users FOR UPDATE")
        .fetch_one(db)
        .await
}

pub async fn count_active_admins(db: impl MySqlExecutor<'_>) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE role = 'admin' AND NOT disabled")
        .fetch_one(db)
        .await
}

pub async fn insert(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    username: &str,
    password_hash: &str,
    role: &str,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(id)
    .bind(username)
    .bind(password_hash)
    .bind(role)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// A new account from registration.
pub struct NewRegistered<'a> {
    pub id: Uuid,
    pub username: &'a str,
    pub password_hash: &'a str,
    pub role: &'a str,
    /// Waits for approval (blocked until then).
    pub pending: bool,
    pub access_until: Option<OffsetDateTime>,
    pub now: OffsetDateTime,
}

pub async fn insert_registered(
    db: impl MySqlExecutor<'_>,
    user: &NewRegistered<'_>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO users (id, username, password_hash, role, created_at, disabled, approval_pending, access_until)          VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(user.id)
    .bind(user.username)
    .bind(user.password_hash)
    .bind(user.role)
    .bind(user.now)
    .bind(user.pending)
    .bind(user.pending)
    .bind(user.access_until)
    .execute(db)
    .await?;
    Ok(())
}

/// Approval finished (or refused by keeping the block): the account no longer waits.
pub async fn clear_approval(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET approval_pending = FALSE WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn find_by_username(
    db: impl MySqlExecutor<'_>,
    username: &str,
) -> sqlx::Result<Option<UserRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE username = ?"
    )))
    .bind(username)
    .fetch_optional(db)
    .await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<UserRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Main users of accounts (without profiles) – user management.
pub async fn list_accounts(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<UserRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE owner_id IS NULL ORDER BY username"
    )))
    .fetch_all(db)
    .await
}

pub async fn list(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<UserRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users ORDER BY username"
    )))
    .fetch_all(db)
    .await
}

pub async fn set_password(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    password_hash: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET password_hash = ? WHERE id = ?")
        .bind(password_hash)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_role(db: impl MySqlExecutor<'_>, id: Uuid, role: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET role = ? WHERE id = ?")
        .bind(role)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_disabled(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    disabled: bool,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET disabled = ? WHERE id = ?")
        .bind(disabled)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Access to for the account and its profiles (`None` = no restriction).
pub async fn set_access_until(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    until: Option<OffsetDateTime>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET access_until = ? WHERE id = ? OR owner_id = ?")
        .bind(until)
        .bind(id)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Exception from the general request limit (`None` = the general limit applies, 0 = no limits). Profiles
/// follow their account.
pub async fn set_list_rate_limit(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    per_minute: Option<u16>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET list_rate_limit = ? WHERE id = ?")
        .bind(per_minute)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Exception from the general limit of videos playing at once (`None` = the general limit, 0 = unlimited).
pub async fn set_max_streams(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    max: Option<u16>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET max_streams = ? WHERE id = ?")
        .bind(max)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM users WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn set_language(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    language: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET language = ? WHERE id = ?")
        .bind(language)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// User language (without loading the whole row).
pub async fn language(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<String>> {
    let row: Option<(Option<String>,)> = sqlx::query_as("SELECT language FROM users WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(row.and_then(|(l,)| l))
}

/// IDs of the account profiles (without the main user).
pub async fn profile_ids(db: impl MySqlExecutor<'_>, owner_id: Uuid) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar("SELECT id FROM users WHERE owner_id = ?")
        .bind(owner_id)
        .fetch_all(db)
        .await
}
