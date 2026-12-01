//! User lists (favorites, watchlist, custom) and their items.

use sqlx::{AssertSqlSafe, FromRow, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct ListRow {
    pub id: Uuid,
    pub user_id: Uuid,
    /// `favorites`, `watchlist`, `custom`
    pub kind: String,
    pub name: String,
    pub description: String,
    /// `private`, `shared` (everyone reads), `shared_edit` (everyone edits items)
    pub visibility: String,
    pub source: Option<String>,
    pub external_id: Option<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    /// Item count (in listings).
    pub item_count: i64,
    /// Number of users the list is shared with.
    pub share_count: i64,
}

const COLUMNS: &str =
    "SELECT l.id, l.user_id, l.kind, l.name, l.description, l.visibility, l.source,
    l.external_id, l.created_at, l.updated_at,
    (SELECT COUNT(*) FROM list_items li WHERE li.list_id = l.id) AS item_count,
    (SELECT COUNT(*) FROM list_shares s WHERE s.list_id = l.id) AS share_count FROM lists l";

const ORDER: &str = "FIELD(l.kind, 'favorites', 'watchlist', 'custom'), l.name";

/// Lists of the user, lists shared with them and lists shared with everyone (own first).
pub async fn visible_to(db: impl MySqlExecutor<'_>, user_id: Uuid) -> sqlx::Result<Vec<ListRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{COLUMNS} WHERE l.user_id = ? OR l.visibility <> 'private'
           OR l.id IN (SELECT list_id FROM list_shares WHERE user_id = ?)
         ORDER BY l.user_id <> ?, {ORDER}"
    )))
    .bind(user_id)
    .bind(user_id)
    .bind(user_id)
    .fetch_all(db)
    .await
}

/// Lists of the user.
pub async fn of_user(db: impl MySqlExecutor<'_>, user_id: Uuid) -> sqlx::Result<Vec<ListRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{COLUMNS} WHERE l.user_id = ? ORDER BY {ORDER}"
    )))
    .bind(user_id)
    .fetch_all(db)
    .await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<ListRow>> {
    sqlx::query_as(AssertSqlSafe(format!("{COLUMNS} WHERE l.id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// System list of the user (`favorites`, `watchlist`).
pub async fn system(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    kind: &str,
) -> sqlx::Result<Option<ListRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{COLUMNS} WHERE l.user_id = ? AND l.kind = ? LIMIT 1"
    )))
    .bind(user_id)
    .bind(kind)
    .fetch_optional(db)
    .await
}

pub async fn insert(db: impl MySqlExecutor<'_>, l: &ListRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO lists (id, user_id, kind, name, description, visibility, source, external_id,
           created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(l.id)
    .bind(l.user_id)
    .bind(&l.kind)
    .bind(&l.name)
    .bind(&l.description)
    .bind(&l.visibility)
    .bind(&l.source)
    .bind(&l.external_id)
    .bind(l.created_at)
    .bind(l.updated_at)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn update(db: impl MySqlExecutor<'_>, l: &ListRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE lists SET name = ?, description = ?, visibility = ?, source = ?, external_id = ?,
           updated_at = ? WHERE id = ?",
    )
    .bind(&l.name)
    .bind(&l.description)
    .bind(&l.visibility)
    .bind(&l.source)
    .bind(&l.external_id)
    .bind(l.updated_at)
    .bind(l.id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM lists WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// List items in order (`item`, `added`).
pub async fn items(
    db: impl MySqlExecutor<'_>,
    list_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, OffsetDateTime)>> {
    sqlx::query_as(
        "SELECT media_item_id, added_at FROM list_items WHERE list_id = ? ORDER BY position, added_at",
    )
    .bind(list_id)
    .fetch_all(db)
    .await
}

/// Adds an item to a list: to a custom one at the end, to favorites and "watchlist" at the start
/// (newest first, like the row on the home page). Returns `false` if the list already
/// was already in it.
pub async fn add(
    db: impl MySqlExecutor<'_>,
    list_id: Uuid,
    item_id: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<bool> {
    let res = sqlx::query(
        "INSERT IGNORE INTO list_items (list_id, media_item_id, position, added_at)
         SELECT ?, ?,
           IF(l.kind = 'custom', COALESCE(MAX(i.position), 0) + 1, COALESCE(MIN(i.position), 1) - 1),
           ?
         FROM lists l LEFT JOIN list_items i ON i.list_id = l.id
         WHERE l.id = ? GROUP BY l.id, l.kind",
    )
    .bind(list_id)
    .bind(item_id)
    .bind(now)
    .bind(list_id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn remove(
    db: impl MySqlExecutor<'_>,
    list_id: Uuid,
    item_id: Uuid,
) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM list_items WHERE list_id = ? AND media_item_id = ?")
        .bind(list_id)
        .bind(item_id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// New order of items by `order` (items outside `order` stay after them).
pub async fn reorder(db: &sqlx::MySqlPool, list_id: Uuid, order: &[Uuid]) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    let offset = order.len() as i32;
    // first move all of them away, then number the given ones from 1
    sqlx::query("UPDATE list_items SET position = position + ? WHERE list_id = ?")
        .bind(offset + 1)
        .bind(list_id)
        .execute(&mut *tx)
        .await?;
    for (i, item) in order.iter().enumerate() {
        sqlx::query("UPDATE list_items SET position = ? WHERE list_id = ? AND media_item_id = ?")
            .bind(i as i32 + 1)
            .bind(list_id)
            .bind(item)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await
}

/// Lists of the user containing the given items: (`item`, `list`, `list kind`).
pub async fn memberships(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    item_ids: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, Uuid, String)>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    // own lists + other people's lists the user may edit
    let mut q = QueryBuilder::new(
        "SELECT li.media_item_id, l.id, l.kind FROM list_items li JOIN lists l ON l.id = li.list_id
         WHERE (l.user_id = ",
    );
    q.push_bind(user_id).push(
        " OR (l.kind = 'custom' AND l.visibility = 'shared_edit') OR (l.kind = 'custom' AND l.id IN
           (SELECT list_id FROM list_shares WHERE can_edit AND user_id = ",
    );
    q.push_bind(user_id).push("))) AND li.media_item_id IN (");
    let mut sep = q.separated(", ");
    for id in item_ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

/// Sharing of a list with a user: `Some(can_edit)`, or `None` when not shared.
pub async fn share_of(
    db: impl MySqlExecutor<'_>,
    list_id: Uuid,
    user_id: Uuid,
) -> sqlx::Result<Option<bool>> {
    sqlx::query_scalar("SELECT can_edit FROM list_shares WHERE list_id = ? AND user_id = ?")
        .bind(list_id)
        .bind(user_id)
        .fetch_optional(db)
        .await
}

/// Sharing of lists with a user (`list`, `can_edit`).
pub async fn shared_with(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, bool)>> {
    sqlx::query_as("SELECT list_id, can_edit FROM list_shares WHERE user_id = ?")
        .bind(user_id)
        .fetch_all(db)
        .await
}

/// Users the list is shared with (`user`, `name`, `can_edit`), by name.
pub async fn shares(
    db: impl MySqlExecutor<'_>,
    list_id: Uuid,
) -> sqlx::Result<Vec<(Uuid, String, bool)>> {
    sqlx::query_as(
        "SELECT s.user_id, u.username, s.can_edit FROM list_shares s JOIN users u ON u.id = s.user_id
         WHERE s.list_id = ? ORDER BY u.username",
    )
    .bind(list_id)
    .fetch_all(db)
    .await
}

/// Replaces the sharing of a list with the given one (`user`, `can_edit`).
pub async fn set_shares(
    db: &sqlx::MySqlPool,
    list_id: Uuid,
    shares: &[(Uuid, bool)],
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    let mut tx = db.begin().await?;
    sqlx::query("DELETE FROM list_shares WHERE list_id = ?")
        .bind(list_id)
        .execute(&mut *tx)
        .await?;
    for (user_id, can_edit) in shares {
        sqlx::query(
            "INSERT INTO list_shares (list_id, user_id, can_edit, created_at) VALUES (?, ?, ?, ?)",
        )
        .bind(list_id)
        .bind(user_id)
        .bind(can_edit)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await
}
