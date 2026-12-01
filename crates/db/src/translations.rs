//! Translations of item metadata (`media_item_translations`).

use sqlx::types::Json;
use sqlx::{FromRow, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct TranslationRow {
    pub media_item_id: Uuid,
    pub language: String,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub genres: Option<Json<Vec<String>>>,
}

/// Deletes the item translations (texts are then taken only from the item itself).
pub async fn delete_for_item(db: impl MySqlExecutor<'_>, item_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM media_item_translations WHERE media_item_id = ?")
        .bind(item_id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn upsert(
    db: impl MySqlExecutor<'_>,
    t: &TranslationRow,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO media_item_translations (media_item_id, language, title, overview, genres, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE title = VALUES(title), overview = VALUES(overview),
           genres = VALUES(genres), updated_at = VALUES(updated_at)",
    )
    .bind(t.media_item_id)
    .bind(&t.language)
    .bind(&t.title)
    .bind(&t.overview)
    .bind(t.genres.as_ref().map(|g| Json(&g.0)))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Item translations in the given languages.
pub async fn for_items(
    db: impl MySqlExecutor<'_>,
    item_ids: &[Uuid],
    languages: &[&str],
) -> sqlx::Result<Vec<TranslationRow>> {
    if item_ids.is_empty() || languages.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT media_item_id, language, title, overview, genres FROM media_item_translations
         WHERE media_item_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in item_ids {
        sep.push_bind(*id);
    }
    q.push(") AND language IN (");
    let mut sep = q.separated(", ");
    for lang in languages {
        sep.push_bind(lang.to_string());
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

/// All translations of one item (editing in the admin).
pub async fn of_item(
    db: impl MySqlExecutor<'_>,
    item_id: Uuid,
) -> sqlx::Result<Vec<TranslationRow>> {
    sqlx::query_as(
        "SELECT media_item_id, language, title, overview, genres FROM media_item_translations
         WHERE media_item_id = ? ORDER BY language",
    )
    .bind(item_id)
    .fetch_all(db)
    .await
}
