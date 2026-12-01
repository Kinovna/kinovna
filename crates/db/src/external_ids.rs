//! External title IDs from other providers (besides TMDB and IMDb in the `media_items` columns).

use sqlx::{MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

/// `(item, provider, ID)` for multiple items.
pub async fn of_items(
    db: impl MySqlExecutor<'_>,
    item_ids: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, String, String)>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT media_item_id, provider, external_id FROM media_item_external_ids WHERE media_item_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in item_ids {
        sep.push_bind(*id);
    }
    q.push(") ORDER BY provider");
    q.build_query_as().fetch_all(db).await
}

pub async fn set(
    db: impl MySqlExecutor<'_>,
    item_id: Uuid,
    provider: &str,
    external_id: &str,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO media_item_external_ids (media_item_id, provider, external_id, updated_at)
         VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE external_id = VALUES(external_id), updated_at = VALUES(updated_at)",
    )
    .bind(item_id)
    .bind(provider)
    .bind(external_id)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, item_id: Uuid, provider: &str) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM media_item_external_ids WHERE media_item_id = ? AND provider = ?")
        .bind(item_id)
        .bind(provider)
        .execute(db)
        .await?;
    Ok(())
}

/// Item ID at a provider (from the table).
pub async fn get(
    db: impl MySqlExecutor<'_>,
    item_id: Uuid,
    provider: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT external_id FROM media_item_external_ids WHERE media_item_id = ? AND provider = ?",
    )
    .bind(item_id)
    .bind(provider)
    .fetch_optional(db)
    .await
}

/// Item of the given kind (`movie`, `series`, ...) with an external ID.
pub async fn find(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    provider: &str,
    external_id: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT e.media_item_id FROM media_item_external_ids e JOIN media_items i ON i.id = e.media_item_id
         WHERE e.provider = ? AND e.external_id = ? AND i.kind = ? LIMIT 1",
    )
    .bind(provider)
    .bind(external_id)
    .bind(kind)
    .fetch_optional(db)
    .await
}

/// Movies and series without an external provider ID (from the table), paged by ID.
pub async fn items_without(
    db: impl MySqlExecutor<'_>,
    provider: &str,
    after: Option<Uuid>,
    limit: u32,
) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT i.id FROM media_items i
         WHERE i.kind IN ('movie', 'series') AND (? IS NULL OR i.id > ?)
           AND NOT EXISTS (SELECT 1 FROM media_item_external_ids e
                           WHERE e.media_item_id = i.id AND e.provider = ?)
         ORDER BY i.id LIMIT ?",
    )
    .bind(after)
    .bind(after)
    .bind(provider)
    .bind(limit)
    .fetch_all(db)
    .await
}

/// All external IDs from the table (`item`, `provider`, `ID`).
pub async fn all(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<(Uuid, String, String)>> {
    sqlx::query_as("SELECT media_item_id, provider, external_id FROM media_item_external_ids")
        .fetch_all(db)
        .await
}
