//! Registration invitations (links `/register?invite=<code>`).

use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct InviteRow {
    pub id: Uuid,
    pub code: String,
    pub role: String,
    pub note: Option<String>,
    /// `None` = unlimited.
    pub max_uses: Option<i32>,
    pub uses: i32,
    pub expires_at: Option<OffsetDateTime>,
    /// Access of the new account in days; `None` = unrestricted.
    pub access_days: Option<i32>,
    pub created_by: Option<Uuid>,
    pub created_at: OffsetDateTime,
}

impl InviteRow {
    /// The link still creates accounts (not expired, uses left).
    pub fn usable(&self, now: OffsetDateTime) -> bool {
        self.expires_at.is_none_or(|e| e > now) && self.max_uses.is_none_or(|m| self.uses < m)
    }
}

const COLUMNS: &str =
    "id, code, role, note, max_uses, uses, expires_at, access_days, created_by, created_at";

pub struct NewInvite<'a> {
    pub id: Uuid,
    pub code: &'a str,
    pub role: &'a str,
    pub note: Option<&'a str>,
    pub max_uses: Option<i32>,
    pub expires_at: Option<OffsetDateTime>,
    pub access_days: Option<i32>,
    pub created_by: Uuid,
    pub created_at: OffsetDateTime,
}

pub async fn insert(db: impl MySqlExecutor<'_>, invite: &NewInvite<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO invites (id, code, role, note, max_uses, expires_at, access_days, created_by, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(invite.id)
    .bind(invite.code)
    .bind(invite.role)
    .bind(invite.note)
    .bind(invite.max_uses)
    .bind(invite.expires_at)
    .bind(invite.access_days)
    .bind(invite.created_by)
    .bind(invite.created_at)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn list(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<InviteRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM invites ORDER BY created_at DESC"
    )))
    .fetch_all(db)
    .await
}

pub async fn find_by_code(
    db: impl MySqlExecutor<'_>,
    code: &str,
) -> sqlx::Result<Option<InviteRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM invites WHERE code = ?"
    )))
    .bind(code)
    .fetch_optional(db)
    .await
}

/// Same as [`find_by_code`] with a row lock (use in a transaction with [`add_use`]).
pub async fn find_by_code_for_update(
    db: impl MySqlExecutor<'_>,
    code: &str,
) -> sqlx::Result<Option<InviteRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM invites WHERE code = ? FOR UPDATE"
    )))
    .bind(code)
    .fetch_optional(db)
    .await
}

pub async fn add_use(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE invites SET uses = uses + 1 WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let done = sqlx::query("DELETE FROM invites WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(done.rows_affected() > 0)
}
