//! How much a deletion takes with it (the limit for plugins acting on a user's behalf).

use sqlx::MySqlExecutor;
use uuid::Uuid;

/// Titles (the item with its seasons and episodes) and their versions.
pub async fn of_item(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<(i64, i64)> {
    sqlx::query_as(
        "WITH RECURSIVE tree (id) AS (
             SELECT id FROM media_items WHERE id = ?
             UNION ALL
             SELECT c.id FROM media_items c JOIN tree t ON c.parent_id = t.id
         )
         SELECT (SELECT COUNT(*) FROM tree),
                (SELECT COUNT(*) FROM media_files f JOIN tree t ON f.media_item_id = t.id)",
    )
    .bind(id)
    .fetch_one(db)
    .await
}

/// Versions stored in a root.
pub async fn of_root(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<i64> {
    count(db, "SELECT COUNT(*) FROM media_files WHERE root_id = ?", id).await
}

/// The account and the profiles that go with it.
pub async fn of_user(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<i64> {
    count(db, "SELECT 1 + COUNT(*) FROM users WHERE owner_id = ?", id).await
}

/// Titles in a list.
pub async fn of_list(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<i64> {
    count(db, "SELECT COUNT(*) FROM list_items WHERE list_id = ?", id).await
}

/// All notifications of a user.
pub async fn of_notifications(db: impl MySqlExecutor<'_>, user: Uuid) -> sqlx::Result<i64> {
    count(
        db,
        "SELECT COUNT(*) FROM notifications WHERE user_id = ?",
        user,
    )
    .await
}

async fn count(db: impl MySqlExecutor<'_>, sql: &'static str, id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar(sql).bind(id).fetch_one(db).await
}
