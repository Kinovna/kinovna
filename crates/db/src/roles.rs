//! User roles: named sets of permission patterns (managed by the administrator).

use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct RoleRow {
    pub key: String,
    pub name: String,
    pub description: String,
    pub builtin: bool,
    pub permissions: Json<Vec<String>>,
    /// Allowed storage locations (`None` = the whole library).
    pub library_access: Option<Json<Vec<crate::visibility::Location>>>,
    pub max_age: Option<u8>,
    pub allow_unrated: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    /// Number of users with the role.
    pub user_count: i64,
}

const SELECT: &str = "SELECT r.`key`, r.name, r.description, r.builtin, r.permissions,
    r.library_access, r.max_age, r.allow_unrated, r.created_at,
    r.updated_at, (SELECT COUNT(*) FROM users u WHERE u.role = r.`key`) AS user_count FROM roles r";

/// All roles (built-in first, then by name).
pub async fn list(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<RoleRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "{SELECT} ORDER BY r.builtin DESC, FIELD(r.`key`, 'admin', 'user'), r.name"
    )))
    .fetch_all(db)
    .await
}

pub async fn get(db: impl MySqlExecutor<'_>, key: &str) -> sqlx::Result<Option<RoleRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{SELECT} WHERE r.`key` = ?")))
        .bind(key)
        .fetch_optional(db)
        .await
}

/// Editable role fields.
pub struct RoleFields<'a> {
    pub name: &'a str,
    pub description: &'a str,
    pub permissions: &'a [String],
    pub library_access: Option<&'a [crate::visibility::Location]>,
    pub max_age: Option<u8>,
    pub allow_unrated: bool,
}

pub async fn insert(
    db: impl MySqlExecutor<'_>,
    key: &str,
    f: &RoleFields<'_>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO roles (`key`, name, description, builtin, permissions, library_access, max_age,
           allow_unrated, created_at, updated_at) VALUES (?, ?, ?, FALSE, ?, ?, ?, ?, ?, ?)",
    )
    .bind(key)
    .bind(f.name)
    .bind(f.description)
    .bind(Json(f.permissions))
    .bind(f.library_access.map(Json))
    .bind(f.max_age)
    .bind(f.allow_unrated)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn update(
    db: impl MySqlExecutor<'_>,
    key: &str,
    f: &RoleFields<'_>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE roles SET name = ?, description = ?, permissions = ?, library_access = ?, max_age = ?,
           allow_unrated = ?, updated_at = ? WHERE `key` = ?",
    )
    .bind(f.name)
    .bind(f.description)
    .bind(Json(f.permissions))
    .bind(f.library_access.map(Json))
    .bind(f.max_age)
    .bind(f.allow_unrated)
    .bind(now)
    .bind(key)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, key: &str) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM roles WHERE `key` = ? AND NOT builtin")
        .bind(key)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Role, name and limits of a user; a profile has the limits of its account.
#[derive(Debug, Clone, FromRow)]
pub struct UserRoleRow {
    pub role: String,
    pub username: String,
    /// The account the profile belongs to (the main user = themselves).
    pub account_id: Uuid,
    pub list_rate_limit: Option<u16>,
    pub max_streams: Option<u16>,
}

/// Role, name and limits of a user (`None` = does not exist).
pub async fn of_user(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<Option<UserRoleRow>> {
    sqlx::query_as(
        "SELECT u.role, u.username, a.id AS account_id, a.list_rate_limit, a.max_streams
         FROM users u JOIN users a ON a.id = COALESCE(u.owner_id, u.id) WHERE u.id = ?",
    )
    .bind(user_id)
    .fetch_optional(db)
    .await
}
