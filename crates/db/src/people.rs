//! People (actors and creators) and their roles in titles.

use sqlx::{FromRow, MySqlConnection, MySqlExecutor, QueryBuilder};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct PersonRow {
    pub id: Uuid,
    pub provider: String,
    pub provider_id: String,
    pub name: String,
    pub profile_url: Option<String>,
    pub birthday: Option<Date>,
    pub deathday: Option<Date>,
    pub place_of_birth: Option<String>,
    pub known_for: Option<String>,
    pub imdb_id: Option<String>,
    pub details_at: Option<OffsetDateTime>,
}

/// Role of a person in a title, to be stored.
#[derive(Debug, Clone)]
pub struct NewCredit {
    pub person_id: Uuid,
    /// `cast` or `crew`
    pub kind: &'static str,
    pub job: String,
    pub character: Option<String>,
    pub order: u16,
}

/// Role in a title together with the person (title detail).
#[derive(Debug, Clone, FromRow)]
pub struct ItemCreditRow {
    pub person_id: Uuid,
    pub name: String,
    pub profile_url: Option<String>,
    pub kind: String,
    pub job: String,
    pub character_name: Option<String>,
}

/// Role of a person (person page): the title and what they did in it.
#[derive(Debug, Clone, FromRow)]
pub struct PersonCreditRow {
    pub media_item_id: Uuid,
    pub kind: String,
    pub job: String,
    pub character_name: Option<String>,
}

/// Creates a person or updates the name and photo (by provider ID). Returns their ID.
pub async fn upsert(
    db: &mut MySqlConnection,
    provider: &str,
    provider_id: &str,
    name: &str,
    profile_url: Option<&str>,
    now: OffsetDateTime,
) -> sqlx::Result<Uuid> {
    sqlx::query(
        "INSERT INTO people (id, provider, provider_id, name, profile_url, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE name = VALUES(name), profile_url = VALUES(profile_url),
           updated_at = VALUES(updated_at)",
    )
    .bind(Uuid::now_v7())
    .bind(provider)
    .bind(provider_id)
    .bind(name)
    .bind(profile_url)
    .bind(now)
    .bind(now)
    .execute(&mut *db)
    .await?;
    sqlx::query_scalar("SELECT id FROM people WHERE provider = ? AND provider_id = ?")
        .bind(provider)
        .bind(provider_id)
        .fetch_one(&mut *db)
        .await
}

/// Replaces roles in a title (on metadata download).
pub async fn replace_credits(
    db: &mut MySqlConnection,
    item_id: Uuid,
    credits: &[NewCredit],
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM item_credits WHERE media_item_id = ?")
        .bind(item_id)
        .execute(&mut *db)
        .await?;
    if credits.is_empty() {
        return Ok(());
    }
    let mut q = QueryBuilder::new(
        "INSERT IGNORE INTO item_credits (media_item_id, person_id, kind, job, character_name, sort_order) ",
    );
    q.push_values(credits, |mut row, c| {
        row.push_bind(item_id)
            .push_bind(c.person_id)
            .push_bind(c.kind)
            .push_bind(&c.job)
            .push_bind(&c.character)
            .push_bind(c.order);
    });
    q.build().execute(&mut *db).await?;
    Ok(())
}

/// Cast and creators of a title (actors by order, then creators by order).
pub async fn credits_of(
    db: impl MySqlExecutor<'_>,
    item_id: Uuid,
) -> sqlx::Result<Vec<ItemCreditRow>> {
    sqlx::query_as(
        "SELECT c.person_id, p.name, p.profile_url, c.kind, c.job, c.character_name
         FROM item_credits c JOIN people p ON p.id = c.person_id
         WHERE c.media_item_id = ? ORDER BY c.kind, c.sort_order",
    )
    .bind(item_id)
    .fetch_all(db)
    .await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<PersonRow>> {
    sqlx::query_as(
        "SELECT id, provider, provider_id, name, profile_url, birthday, deathday, place_of_birth,
           known_for, imdb_id, details_at FROM people WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Person details from the provider (person page).
pub struct PersonDetails<'a> {
    pub name: &'a str,
    pub profile_url: Option<&'a str>,
    pub birthday: Option<Date>,
    pub deathday: Option<Date>,
    pub place_of_birth: Option<&'a str>,
    pub known_for: Option<&'a str>,
    pub imdb_id: Option<&'a str>,
}

pub async fn set_details(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    d: &PersonDetails<'_>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE people SET name = ?, profile_url = COALESCE(?, profile_url), birthday = ?, deathday = ?,
           place_of_birth = ?, known_for = ?, imdb_id = ?, details_at = ?, updated_at = ? WHERE id = ?",
    )
    .bind(d.name)
    .bind(d.profile_url)
    .bind(d.birthday)
    .bind(d.deathday)
    .bind(d.place_of_birth)
    .bind(d.known_for)
    .bind(d.imdb_id)
    .bind(now)
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Stored biography in a language and when it was downloaded (`None` = not downloaded yet).
pub async fn biography(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    language: &str,
) -> sqlx::Result<Option<(Option<String>, OffsetDateTime)>> {
    sqlx::query_as(
        "SELECT biography, fetched_at FROM person_bios WHERE person_id = ? AND language = ?",
    )
    .bind(id)
    .bind(language)
    .fetch_optional(db)
    .await
}

pub async fn save_biography(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    language: &str,
    biography: Option<&str>,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO person_bios (person_id, language, biography, fetched_at) VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE biography = VALUES(biography), fetched_at = VALUES(fetched_at)",
    )
    .bind(id)
    .bind(language)
    .bind(biography)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

/// Roles of a person in library movies and series that the user role can see.
pub async fn credits_of_person(
    db: impl MySqlExecutor<'_>,
    person_id: Uuid,
    visibility: &crate::visibility::Visibility,
) -> sqlx::Result<Vec<PersonCreditRow>> {
    let mut q = QueryBuilder::new(
        "SELECT c.media_item_id, c.kind, c.job, c.character_name FROM item_credits c
         JOIN media_items i ON i.id = c.media_item_id
         WHERE i.kind IN ('movie', 'series') AND c.person_id = ",
    );
    q.push_bind(person_id);
    crate::visibility::push_condition(&mut q, visibility, "i");
    q.push(" ORDER BY i.year DESC, i.sort_title, c.kind, c.sort_order");
    q.build_query_as().fetch_all(db).await
}
