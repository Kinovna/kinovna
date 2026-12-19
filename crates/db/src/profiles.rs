//! Profiles under one account and the parental lock. A profile is a user with `owner_id` (own
//! history, lists and settings) that does not log in with a password. A restricted profile sees titles over
//! the limit with a lock; they play after entering the account PIN, which unlocks the title for a while.

use std::collections::HashSet;

use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::visibility::root_title_sql;

/// Content restriction of a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restriction {
    /// Highest age without a lock (`None` = no age restriction).
    pub max_age: Option<u8>,
    /// Titles without a rating are locked under an age restriction.
    pub allow_unrated: bool,
    /// Adult content is locked.
    pub block_adult: bool,
    /// Locked genres (in any language of the title).
    pub blocked_genres: Vec<String>,
    /// Locked titles are left out of listings instead of being shown with a lock.
    pub hide_locked: bool,
}

impl Default for Restriction {
    fn default() -> Self {
        Self {
            max_age: None,
            allow_unrated: true,
            block_adult: false,
            blocked_genres: Vec::new(),
            hide_locked: true,
        }
    }
}

impl Restriction {
    /// Profile without restrictions (nothing is locked).
    pub fn is_none(&self) -> bool {
        self.max_age.is_none() && !self.block_adult && self.blocked_genres.is_empty()
    }
}

/// Account profile (including the main user) with restrictions.
#[derive(Debug, Clone, FromRow)]
pub struct ProfileRow {
    pub id: Uuid,
    pub owner_id: Option<Uuid>,
    pub username: String,
    pub display_name: Option<String>,
    pub avatar_color: Option<String>,
    /// Token of the profile picture, `None` = the color circle.
    pub avatar_image: Option<String>,
    pub max_age: Option<u8>,
    pub allow_unrated: bool,
    pub block_adult: bool,
    pub blocked_genres: Option<Json<Vec<String>>>,
    pub hide_locked: bool,
    pub created_at: OffsetDateTime,
}

impl ProfileRow {
    /// Profile restriction; the main user of the account has none.
    pub fn restriction(&self) -> Restriction {
        if self.owner_id.is_none() {
            return Restriction::default();
        }
        Restriction {
            max_age: self.max_age,
            allow_unrated: self.allow_unrated,
            block_adult: self.block_adult,
            blocked_genres: self
                .blocked_genres
                .as_ref()
                .map(|g| g.0.clone())
                .unwrap_or_default(),
            hide_locked: self.hide_locked,
        }
    }

    /// Account the profile belongs to (the main user to themselves).
    pub fn account_id(&self) -> Uuid {
        self.owner_id.unwrap_or(self.id)
    }
}

const COLUMNS: &str =
    "id, owner_id, username, display_name, avatar_color, avatar_image, max_age, allow_unrated,
    block_adult, blocked_genres, hide_locked, created_at";

/// Profile (user) by ID.
pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<ProfileRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE id = ?"
    )))
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Main user and profiles of the account (main first, then by creation), without disabled ones.
pub async fn of_account(
    db: impl MySqlExecutor<'_>,
    account_id: Uuid,
) -> sqlx::Result<Vec<ProfileRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM users WHERE (id = ? OR owner_id = ?) AND NOT disabled
         ORDER BY owner_id IS NOT NULL, created_at"
    )))
    .bind(account_id)
    .bind(account_id)
    .fetch_all(db)
    .await
}

pub struct NewProfile<'a> {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub username: &'a str,
    pub display_name: &'a str,
    pub avatar_color: Option<&'a str>,
    pub role: &'a str,
    pub now: OffsetDateTime,
}

/// Creates a profile. It has no password (`!` is not a valid hash), so one cannot log in with it. The access
/// expiry (subscription) is taken over from the account.
pub async fn insert(db: impl MySqlExecutor<'_>, p: &NewProfile<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO users (id, owner_id, username, display_name, avatar_color, password_hash, role, created_at, access_until)
         SELECT ?, o.id, ?, ?, ?, '!', ?, ?, o.access_until FROM users o WHERE o.id = ?",
    )
    .bind(p.id)
    .bind(p.username)
    .bind(p.display_name)
    .bind(p.avatar_color)
    .bind(p.role)
    .bind(p.now)
    .bind(p.owner_id)
    .execute(db)
    .await?;
    Ok(())
}

/// Name and color of a profile.
pub async fn set_appearance(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    display_name: Option<&str>,
    avatar_color: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET display_name = ?, avatar_color = ? WHERE id = ?")
        .bind(display_name)
        .bind(avatar_color)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Profile picture token (`None` = back to the color circle).
pub async fn set_avatar_image(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    token: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET avatar_image = ? WHERE id = ?")
        .bind(token)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Profile restriction.
pub async fn set_restriction(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    r: &Restriction,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE users SET max_age = ?, allow_unrated = ?, block_adult = ?, blocked_genres = ?,
         hide_locked = ? WHERE id = ?",
    )
    .bind(r.max_age)
    .bind(r.allow_unrated)
    .bind(r.block_adult)
    .bind((!r.blocked_genres.is_empty()).then_some(Json(&r.blocked_genres)))
    .bind(r.hide_locked)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Account PIN hash.
pub async fn pin_hash(
    db: impl MySqlExecutor<'_>,
    account_id: Uuid,
) -> sqlx::Result<Option<String>> {
    let row: Option<(Option<String>,)> =
        sqlx::query_as("SELECT pin_hash FROM users WHERE id = ? AND owner_id IS NULL")
            .bind(account_id)
            .fetch_optional(db)
            .await?;
    Ok(row.and_then(|(h,)| h))
}

/// Sets (or removes) the account PIN.
pub async fn set_pin_hash(
    db: impl MySqlExecutor<'_>,
    account_id: Uuid,
    hash: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE users SET pin_hash = ? WHERE id = ? AND owner_id IS NULL")
        .bind(hash)
        .bind(account_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Title (movie or series) the item belongs to.
pub async fn root_title(db: impl MySqlExecutor<'_>, item_id: Uuid) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM media_items i WHERE i.id = ?",
        root_title_sql("i")
    )))
    .bind(item_id)
    .fetch_optional(db)
    .await
}

/// Unlocks a title in the profile until `until`.
pub async fn unlock(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    title_id: Uuid,
    until: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO profile_unlocks (user_id, media_item_id, expires_at) VALUES (?, ?, ?)
         ON DUPLICATE KEY UPDATE expires_at = VALUES(expires_at)",
    )
    .bind(user_id)
    .bind(title_id)
    .bind(until)
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes expired unlocks.
pub async fn prune_unlocks(db: impl MySqlExecutor<'_>, now: OffsetDateTime) -> sqlx::Result<u64> {
    let res = sqlx::query("DELETE FROM profile_unlocks WHERE expires_at <= ?")
        .bind(now)
        .execute(db)
        .await?;
    Ok(res.rows_affected())
}

/// Which items are locked for the profile: the title (movie or series, for seasons and episodes their
/// series) is over the age limit, adult, or has a locked genre and is not unlocked.
pub async fn locked_ids(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    ids: &[Uuid],
    r: &Restriction,
    now: OffsetDateTime,
) -> sqlx::Result<HashSet<Uuid>> {
    if ids.is_empty() || r.is_none() {
        return Ok(HashSet::new());
    }
    let mut q = QueryBuilder::new(format!(
        "SELECT i.id FROM media_items i JOIN media_items t ON t.id = {} WHERE i.id IN (",
        root_title_sql("i")
    ));
    let mut sep = q.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    q.push(") AND ");
    push_locked(&mut q, "t", user_id, r, now);
    let locked: Vec<Uuid> = q.build_query_scalar().fetch_all(db).await?;
    Ok(locked.into_iter().collect())
}

/// Pushes a condition that title `title` (a movie or series row) is locked for the profile: over the age
/// limit, adult or with a locked genre, and not unlocked with the PIN. Shared by `locked_ids` and the
/// listing filter of a profile that hides locked titles (`visibility::push_condition`).
pub(crate) fn push_locked(
    q: &mut QueryBuilder<sqlx::MySql>,
    title: &str,
    user_id: Uuid,
    r: &Restriction,
    now: OffsetDateTime,
) {
    q.push(format!(
        "(NOT EXISTS (SELECT 1 FROM profile_unlocks u
            WHERE u.media_item_id = {title}.id AND u.user_id = "
    ))
    .push_bind(user_id)
    .push(" AND u.expires_at > ")
    .push_bind(now)
    .push(") AND (1 = 0");
    if let Some(max) = r.max_age {
        q.push(format!(" OR COALESCE({title}.age_rating, "))
            .push_bind(if r.allow_unrated { 0u8 } else { u8::MAX })
            .push(") > ")
            .push_bind(max);
    }
    if r.block_adult {
        q.push(format!(" OR {title}.adult"));
    }
    if !r.blocked_genres.is_empty() {
        let genres = serde_json::to_string(&r.blocked_genres).unwrap_or_else(|_| "[]".into());
        q.push(format!(
            " OR JSON_OVERLAPS(COALESCE({title}.genres, '[]'), "
        ))
        .push_bind(genres.clone())
        .push(format!(
            ") OR EXISTS (SELECT 1 FROM media_item_translations tt
                 WHERE tt.media_item_id = {title}.id AND JSON_OVERLAPS(COALESCE(tt.genres, '[]'), "
        ))
        .push_bind(genres)
        .push("))");
    }
    q.push("))");
}
