//! User notifications (the bell in the header).

use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow, PartialEq, Eq)]
pub struct NotificationRow {
    pub id: Uuid,
    pub user_id: Uuid,
    pub source: String,
    pub title: String,
    pub body: Option<String>,
    pub link: Option<String>,
    pub created_at: OffsetDateTime,
    pub read_at: Option<OffsetDateTime>,
}

pub struct NewNotification<'a> {
    pub id: Uuid,
    pub user_id: Uuid,
    pub source: &'a str,
    pub title: &'a str,
    pub body: Option<&'a str>,
    pub link: Option<&'a str>,
    pub now: OffsetDateTime,
}

pub async fn insert(db: impl MySqlExecutor<'_>, n: &NewNotification<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO notifications (id, user_id, source, title, body, link, created_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(n.id)
    .bind(n.user_id)
    .bind(n.source)
    .bind(n.title)
    .bind(n.body)
    .bind(n.link)
    .bind(n.now)
    .execute(db)
    .await?;
    Ok(())
}

/// Latest notifications of the user.
pub async fn list(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    limit: u32,
) -> sqlx::Result<Vec<NotificationRow>> {
    sqlx::query_as(
        "SELECT id, user_id, source, title, body, link, created_at, read_at FROM notifications
         WHERE user_id = ? ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(db)
    .await
}

pub async fn unread(db: impl MySqlExecutor<'_>, user_id: Uuid) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT COUNT(*) FROM notifications WHERE user_id = ? AND read_at IS NULL")
        .bind(user_id)
        .fetch_one(db)
        .await
}

/// Marks one notification (`Some`) or all (`None`) as read.
pub async fn mark_read(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    id: Option<Uuid>,
    now: OffsetDateTime,
) -> sqlx::Result<u64> {
    let result = match id {
        Some(id) => sqlx::query(
            "UPDATE notifications SET read_at = ? WHERE user_id = ? AND id = ? AND read_at IS NULL",
        )
        .bind(now)
        .bind(user_id)
        .bind(id)
        .execute(db)
        .await?,
        None => {
            sqlx::query(
                "UPDATE notifications SET read_at = ? WHERE user_id = ? AND read_at IS NULL",
            )
            .bind(now)
            .bind(user_id)
            .execute(db)
            .await?
        }
    };
    Ok(result.rows_affected())
}

/// Deletes one notification (`Some`) or all (`None`); returns the number deleted.
pub async fn delete(
    db: impl MySqlExecutor<'_>,
    user_id: Uuid,
    id: Option<Uuid>,
) -> sqlx::Result<u64> {
    let result = match id {
        Some(id) => {
            sqlx::query("DELETE FROM notifications WHERE user_id = ? AND id = ?")
                .bind(user_id)
                .bind(id)
                .execute(db)
                .await?
        }
        None => {
            sqlx::query("DELETE FROM notifications WHERE user_id = ?")
                .bind(user_id)
                .execute(db)
                .await?
        }
    };
    Ok(result.rows_affected())
}

/// Keeps only the `keep` latest notifications for the user.
pub async fn prune(db: impl MySqlExecutor<'_>, user_id: Uuid, keep: u32) -> sqlx::Result<u64> {
    // MariaDB does not allow LIMIT in a subquery with IN, hence the boundary via OFFSET in a derived table
    let result = sqlx::query(
        "DELETE FROM notifications WHERE user_id = ? AND created_at < (
           SELECT created_at FROM (
             SELECT created_at FROM notifications WHERE user_id = ?
             ORDER BY created_at DESC LIMIT 1 OFFSET ?
           ) AS oldest_kept
         )",
    )
    .bind(user_id)
    .bind(user_id)
    .bind(keep.saturating_sub(1))
    .execute(db)
    .await?;
    Ok(result.rows_affected())
}
