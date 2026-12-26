//! Library items (`movie`, `series` → `season` → `episode`) and images.

use sqlx::types::Json;
use sqlx::{AssertSqlSafe, FromRow, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct ItemRow {
    pub id: Uuid,
    pub kind: String,
    pub parent_id: Option<Uuid>,
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: Option<String>,
    pub year: Option<i16>,
    pub season_number: Option<i16>,
    pub episode_number: Option<i16>,
    pub episode_number_end: Option<i16>,
    pub overview: Option<String>,
    pub runtime_minutes: Option<i16>,
    pub genres: Option<Json<Vec<String>>>,
    pub tmdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    /// Minimum viewer age (movies and series).
    pub age_rating: Option<u8>,
    /// Adult content (movies and series).
    pub adult: bool,
    /// TMDB rating (0–10) and vote count.
    pub rating: Option<f32>,
    pub rating_votes: Option<u32>,
    pub metadata_locked: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

/// Columns of an item row (`ItemRow`) over alias `i`; the only place where they are enumerated.
macro_rules! item_columns {
    () => {
        "i.id, i.kind, i.parent_id, i.title, i.original_title, i.sort_title, i.year, i.season_number,
    i.episode_number, i.episode_number_end, i.overview, i.runtime_minutes, i.genres, i.tmdb_id, i.imdb_id,
    i.age_rating, i.adult, i.rating, i.rating_votes, i.metadata_locked, i.created_at, i.updated_at"
    };
}

/// `ItemRow` columns for custom queries elsewhere (`SELECT {COLUMNS} FROM media_items i …`).
pub const COLUMNS: &str = item_columns!();

const SELECT: &str = concat!("SELECT ", item_columns!(), " FROM media_items i");

pub async fn insert(db: impl MySqlExecutor<'_>, i: &ItemRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO media_items (id, kind, parent_id, title, original_title, sort_title, year, season_number,
           episode_number, episode_number_end, overview, runtime_minutes, genres, tmdb_id, imdb_id, age_rating,
           adult, rating, rating_votes, metadata_locked, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(i.id)
    .bind(&i.kind)
    .bind(i.parent_id)
    .bind(&i.title)
    .bind(&i.original_title)
    .bind(&i.sort_title)
    .bind(i.year)
    .bind(i.season_number)
    .bind(i.episode_number)
    .bind(i.episode_number_end)
    .bind(&i.overview)
    .bind(i.runtime_minutes)
    .bind(&i.genres)
    .bind(i.tmdb_id)
    .bind(&i.imdb_id)
    .bind(i.age_rating)
    .bind(i.adult)
    .bind(i.rating)
    .bind(i.rating_votes)
    .bind(i.metadata_locked)
    .bind(i.created_at)
    .bind(i.updated_at)
    .execute(db)
    .await?;
    Ok(())
}

/// Metadata source of a title (`None` = TMDB or manual, `jellyfin` = copy from Jellyfin).
pub async fn metadata_source(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<String>> {
    Ok(sqlx::query_scalar::<_, Option<String>>(
        "SELECT metadata_source FROM media_items WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?
    .flatten())
}

pub async fn set_metadata_source(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    source: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE media_items SET metadata_source = ? WHERE id = ?")
        .bind(source)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Seasons and episodes of a title without a file and without an ID at source `provider` (leftovers of the structure
/// from TMDB on a title taken over from a source): episodes, then seasons that were left empty.
pub async fn orphans_of_source(
    db: &sqlx::MySqlPool,
    title_id: Uuid,
    provider: &str,
) -> sqlx::Result<Vec<Uuid>> {
    let episodes: Vec<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT e.id, e.parent_id FROM media_items e JOIN media_items s ON s.id = e.parent_id
         WHERE s.parent_id = ? AND e.kind = 'episode'
           AND NOT EXISTS (SELECT 1 FROM media_files f WHERE f.media_item_id = e.id)
           AND NOT EXISTS (SELECT 1 FROM media_item_external_ids x
                           WHERE x.media_item_id = e.id AND x.provider = ?)",
    )
    .bind(title_id)
    .bind(provider)
    .fetch_all(db)
    .await?;
    let seasons: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT s.id, (SELECT COUNT(*) FROM media_items e WHERE e.parent_id = s.id) FROM media_items s
         WHERE s.parent_id = ? AND s.kind = 'season'
           AND NOT EXISTS (SELECT 1 FROM media_item_external_ids x
                           WHERE x.media_item_id = s.id AND x.provider = ?)",
    )
    .bind(title_id)
    .bind(provider)
    .fetch_all(db)
    .await?;
    let mut ids: Vec<Uuid> = episodes.iter().map(|(id, _)| *id).collect();
    // a season from which all episodes disappeared (or that never had any)
    for (season, children) in seasons {
        let orphaned = episodes
            .iter()
            .filter(|(_, parent)| *parent == season)
            .count() as i64;
        if orphaned == children {
            ids.push(season);
        }
    }
    Ok(ids)
}

/// Air date of an episode (from metadata).
pub async fn set_air_date(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    air_date: Option<time::Date>,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE media_items SET air_date = ? WHERE id = ? AND NOT (air_date <=> ?)")
        .bind(air_date)
        .bind(id)
        .bind(air_date)
        .execute(db)
        .await?;
    Ok(())
}

/// Episodes of a series aired between `from` and `to` (inclusive), sorted by season and number.
pub async fn episodes_aired(
    db: impl MySqlExecutor<'_>,
    series_id: Uuid,
    from: time::Date,
    to: time::Date,
) -> sqlx::Result<Vec<(Uuid, time::Date)>> {
    sqlx::query_as(
        "SELECT e.id, e.air_date FROM media_items e
         JOIN media_items s ON s.id = e.parent_id
         WHERE s.parent_id = ? AND e.kind = 'episode' AND e.air_date BETWEEN ? AND ?
         ORDER BY e.season_number, e.episode_number",
    )
    .bind(series_id)
    .bind(from)
    .bind(to)
    .fetch_all(db)
    .await
}

/// Latest known air date of an episode of a series (`None` = the metadata has no dates yet).
pub async fn last_air_date(
    db: impl MySqlExecutor<'_>,
    series_id: Uuid,
) -> sqlx::Result<Option<time::Date>> {
    sqlx::query_scalar(
        "SELECT MAX(e.air_date) FROM media_items e
         JOIN media_items s ON s.id = e.parent_id
         WHERE s.parent_id = ? AND e.kind = 'episode'",
    )
    .bind(series_id)
    .fetch_one(db)
    .await
}

/// Saves all editable fields of an item.
pub async fn update(db: impl MySqlExecutor<'_>, i: &ItemRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_items SET title = ?, original_title = ?, sort_title = ?, year = ?, season_number = ?,
           episode_number = ?, episode_number_end = ?, overview = ?, runtime_minutes = ?, genres = ?, tmdb_id = ?,
           imdb_id = ?, age_rating = ?, adult = ?, rating = ?, rating_votes = ?, metadata_locked = ?, updated_at = ?
           WHERE id = ?",
    )
    .bind(&i.title)
    .bind(&i.original_title)
    .bind(&i.sort_title)
    .bind(i.year)
    .bind(i.season_number)
    .bind(i.episode_number)
    .bind(i.episode_number_end)
    .bind(&i.overview)
    .bind(i.runtime_minutes)
    .bind(&i.genres)
    .bind(i.tmdb_id)
    .bind(&i.imdb_id)
    .bind(i.age_rating)
    .bind(i.adult)
    .bind(i.rating)
    .bind(i.rating_votes)
    .bind(i.metadata_locked)
    .bind(i.updated_at)
    .bind(i.id)
    .execute(db)
    .await?;
    Ok(())
}

/// Multiple items at once (order is not guaranteed).
pub async fn get_many(db: impl MySqlExecutor<'_>, ids: &[Uuid]) -> sqlx::Result<Vec<ItemRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(SELECT);
    q.push(" WHERE i.id IN (");
    let mut sep = q.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<ItemRow>> {
    sqlx::query_as(AssertSqlSafe(format!("{SELECT} WHERE i.id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Movie or series with the same TMDB ID.
pub async fn find_by_tmdb(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    tmdb_id: i32,
) -> sqlx::Result<Option<ItemRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE i.kind = ? AND i.tmdb_id = ? AND i.parent_id IS NULL LIMIT 1"
    )))
    .bind(kind)
    .bind(tmdb_id)
    .fetch_optional(db)
    .await
}

/// Movie or series by IMDb ID.
pub async fn find_by_imdb(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    imdb_id: &str,
) -> sqlx::Result<Option<ItemRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE i.kind = ? AND i.imdb_id = ? AND i.parent_id IS NULL LIMIT 1"
    )))
    .bind(kind)
    .bind(imdb_id)
    .fetch_optional(db)
    .await
}

/// Movie or series by an external ID of another provider (external ID table).
pub async fn find_by_external(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    provider: &str,
    external_id: &str,
) -> sqlx::Result<Option<ItemRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE i.kind = ? AND i.parent_id IS NULL AND EXISTS (
             SELECT 1 FROM media_item_external_ids e
             WHERE e.media_item_id = i.id AND e.provider = ? AND e.external_id = ?) LIMIT 1"
    )))
    .bind(kind)
    .bind(provider)
    .bind(external_id)
    .fetch_optional(db)
    .await
}

/// TMDB IDs of items already in the library (to mark search results).
pub async fn existing_tmdb(
    db: impl MySqlExecutor<'_>,
    kind: &str,
    ids: &[i32],
) -> sqlx::Result<Vec<(i32, Uuid)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT tmdb_id, id FROM media_items WHERE parent_id IS NULL AND kind = ",
    );
    q.push_bind(kind).push(" AND tmdb_id IN (");
    let mut sep = q.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

/// Direct children sorted by season/episode number.
pub async fn children(db: impl MySqlExecutor<'_>, parent_id: Uuid) -> sqlx::Result<Vec<ItemRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} WHERE i.parent_id = ? ORDER BY i.season_number, i.episode_number, i.sort_title"
    )))
    .bind(parent_id)
    .fetch_all(db)
    .await
}

/// All episodes of a series (across seasons).
pub async fn episodes_of_series(
    db: impl MySqlExecutor<'_>,
    series_id: Uuid,
) -> sqlx::Result<Vec<ItemRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{SELECT} JOIN media_items s ON s.id = i.parent_id
         WHERE s.parent_id = ? AND i.kind = 'episode' ORDER BY i.season_number, i.episode_number"
    )))
    .bind(series_id)
    .fetch_all(db)
    .await
}

/// Movies and series from TMDB (scheduled refresh; locked fields are protected by `refresh` itself).
pub async fn refreshable(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<Uuid>> {
    // the title source decides the refresh (TMDB, IMDb, plugin source; a copy from another server does not)
    sqlx::query_scalar(
        "SELECT id FROM media_items WHERE kind IN ('movie', 'series')
           AND (tmdb_id IS NOT NULL OR imdb_id IS NOT NULL OR metadata_source IS NOT NULL)
         ORDER BY updated_at",
    )
    .fetch_all(db)
    .await
}

/// Titles whose metadata the nightly refresh updates: every night those that still change (this and the last
/// year, added in the last month, series with an episode aired in the last 60 days or announced), of the
/// others one part in `days`, so each comes up once in that many nights. A title missed on its night
/// (server off, an error) is taken on the next one.
pub async fn due_for_refresh(db: impl MySqlExecutor<'_>, days: i64) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar(
        "SELECT i.id FROM media_items i
         LEFT JOIN (SELECT DISTINCT s.parent_id AS id FROM media_items e
                    JOIN media_items s ON s.id = e.parent_id AND s.kind = 'season'
                    WHERE e.kind = 'episode' AND e.air_date > UTC_DATE() - INTERVAL 60 DAY) airing
           ON airing.id = i.id
         WHERE i.kind IN ('movie', 'series')
           AND (i.tmdb_id IS NOT NULL OR i.imdb_id IS NOT NULL OR i.metadata_source IS NOT NULL)
           AND (i.year IS NULL OR i.year >= YEAR(UTC_DATE()) - 1
             OR i.created_at > UTC_TIMESTAMP() - INTERVAL 30 DAY
             OR airing.id IS NOT NULL
             OR CRC32(HEX(i.id)) % ? = TO_DAYS(UTC_DATE()) % ?
             OR (NOT i.metadata_locked AND i.updated_at < UTC_TIMESTAMP() - INTERVAL ? + 1 DAY))
         ORDER BY i.updated_at",
    )
    .bind(days)
    .bind(days)
    .bind(days)
    .fetch_all(db)
    .await
}

pub async fn set_locked(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    locked: bool,
    now: OffsetDateTime,
) -> sqlx::Result<bool> {
    let res =
        sqlx::query("UPDATE media_items SET metadata_locked = ?, updated_at = ? WHERE id = ?")
            .bind(locked)
            .bind(now)
            .bind(id)
            .execute(db)
            .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM media_items WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Filters of the `GET /items` listing.
#[derive(Debug, Default, Clone)]
pub struct ListFilter {
    pub kind: Option<String>,
    pub q: Option<String>,
    pub genre: Option<String>,
    /// Titles in which the person acts or is a creator.
    pub person: Option<Uuid>,
    pub year: Option<i16>,
    pub resolution: Option<String>,
    pub hdr: Option<String>,
    pub atmos: Option<bool>,
    pub audio_lang: Option<String>,
    pub subtitle_lang: Option<String>,
    /// `title`, `year`, `added`, `rating`
    pub sort: Option<String>,
    /// Sort direction, `None` = the default direction of the given sort.
    pub descending: Option<bool>,
    pub offset: u32,
    pub limit: u32,
    /// Content restriction of the user role.
    pub visibility: crate::visibility::Visibility,
}

pub(crate) fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

/// Genres of movies and series that the role can see: in language `lang` (translation, otherwise the title base
/// genres) with the title count, sorted by count and name. `kind` = only movies or only series.
pub async fn genres(
    db: impl MySqlExecutor<'_>,
    lang: &str,
    kind: Option<&str>,
    visibility: &crate::visibility::Visibility,
) -> sqlx::Result<Vec<(String, u32)>> {
    let mut q = QueryBuilder::new(
        "SELECT COALESCE(t.genres, i.genres) FROM media_items i
         LEFT JOIN media_item_translations t ON t.media_item_id = i.id AND t.language = ",
    );
    q.push_bind(lang.to_owned());
    match kind {
        Some(kind) => q.push(" WHERE i.kind = ").push_bind(kind.to_owned()),
        None => q.push(" WHERE i.kind IN ('movie', 'series')"),
    };
    crate::visibility::push_condition(&mut q, visibility, "i");
    let rows: Vec<(Option<Json<Vec<String>>>,)> = q.build_query_as().fetch_all(db).await?;
    let mut counts: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    for genres in rows.into_iter().filter_map(|(g,)| g) {
        for genre in genres.0 {
            let genre = genre.trim();
            if !genre.is_empty() {
                *counts.entry(genre.to_owned()).or_default() += 1;
            }
        }
    }
    let mut out: Vec<_> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok(out)
}

/// Listing of movies and series (without seasons and episodes unless `kind` says otherwise).
pub async fn list(db: impl MySqlExecutor<'_>, f: &ListFilter) -> sqlx::Result<Vec<ItemRow>> {
    // First only the IDs of the page: the sort goes over the whole library and `idx_media_items_listing`
    // has all its keys, so the wide rows are read just for the page itself.
    let mut q = QueryBuilder::new(concat!(
        "SELECT ",
        item_columns!(),
        " FROM (SELECT i.id FROM media_items i WHERE 1 = 1"
    ));
    match &f.kind {
        Some(kind) => {
            q.push(" AND i.kind = ").push_bind(kind.clone());
        }
        None => {
            q.push(" AND i.kind IN ('movie', 'series')");
        }
    }
    if let Some(text) = f.q.as_deref().filter(|s| !s.trim().is_empty()) {
        // every word (without its ending, Czech is inflected) in the title in any language, in any
        // order ("Lucie Bílá – Vánoční
        // galakoncert" also finds "Vánoční galakoncert Lucie Bílé" just by the shared words)
        let words: Vec<&str> = text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| w.chars().count() >= 2)
            .take(8)
            .collect();
        let words = if words.is_empty() {
            vec![text.trim()]
        } else {
            words
        };
        for word in words {
            let like = format!("%{}%", escape_like(&word_stem(word)));
            q.push(" AND (i.title LIKE ")
                .push_bind(like.clone())
                .push(" OR i.original_title LIKE ")
                .push_bind(like.clone())
                .push(
                    " OR EXISTS (SELECT 1 FROM media_item_translations t
                      WHERE t.media_item_id = i.id AND t.title LIKE ",
                )
                .push_bind(like)
                .push("))");
        }
    }
    if let Some(person) = f.person {
        q.push(" AND EXISTS (SELECT 1 FROM item_credits c WHERE c.media_item_id = i.id AND c.person_id = ")
            .push_bind(person)
            .push(")");
    }
    if let Some(genre) = &f.genre {
        q.push(" AND (JSON_CONTAINS(i.genres, JSON_QUOTE(")
            .push_bind(genre.clone())
            .push(
                ")) OR EXISTS (SELECT 1 FROM media_item_translations t
                  WHERE t.media_item_id = i.id AND JSON_CONTAINS(t.genres, JSON_QUOTE(",
            )
            .push_bind(genre.clone())
            .push("))))");
    }
    if let Some(year) = f.year {
        q.push(" AND i.year = ").push_bind(year);
    }
    // version filters: for series via episodes
    let mut file_conditions: Vec<(&str, Option<String>)> = Vec::new();
    if let Some(r) = &f.resolution {
        file_conditions.push(("f.resolution_class = ", Some(r.clone())));
    }
    if let Some(h) = &f.hdr {
        file_conditions.push(("FIND_IN_SET(", Some(h.clone())));
    }
    if f.atmos == Some(true) {
        file_conditions.push(("f.has_atmos", None));
    }
    if let Some(l) = &f.audio_lang {
        file_conditions.push((
            "JSON_CONTAINS(f.audio_languages, JSON_QUOTE(",
            Some(l.clone()),
        ));
    }
    if let Some(l) = &f.subtitle_lang {
        file_conditions.push((
            "JSON_CONTAINS(f.subtitle_languages, JSON_QUOTE(",
            Some(l.clone()),
        ));
    }
    if !file_conditions.is_empty() {
        // Two separate branches (title files / series episode files), each uses an index
        // (idx_media_files_item, idx_media_items_parent). A single condition with OR over a LEFT JOIN
        // could not use an index and scanned the whole media_files for every title (minutes, 504).
        let push_conditions = |q: &mut QueryBuilder<sqlx::MySql>| {
            for (cond, value) in &file_conditions {
                q.push(" AND ").push(*cond);
                if let Some(v) = value {
                    q.push_bind(v.clone());
                    if cond.starts_with("FIND_IN_SET") {
                        q.push(", f.hdr_formats) > 0");
                    } else if cond.starts_with("JSON_CONTAINS") {
                        q.push("))");
                    }
                }
            }
        };
        q.push(" AND (EXISTS (SELECT 1 FROM media_files f WHERE f.media_item_id = i.id");
        push_conditions(&mut q);
        q.push(
            ") OR EXISTS (SELECT 1 FROM media_items s
              JOIN media_items e ON e.parent_id = s.id
              JOIN media_files f ON f.media_item_id = e.id
              WHERE s.parent_id = i.id",
        );
        push_conditions(&mut q);
        q.push("))");
    }
    crate::visibility::push_condition(&mut q, &f.visibility, "i");
    // default direction: name ascending, year, date added and rating descending; titles without a year
    // or rating always last
    let sort = f.sort.as_deref().unwrap_or("title");
    let descending = f
        .descending
        .unwrap_or(matches!(sort, "year" | "added" | "rating"));
    let dir = if descending { "DESC" } else { "ASC" };
    let order = match sort {
        "year" => format!(" ORDER BY i.year IS NULL, i.year {dir}, i.sort_title, i.id"),
        // when a file was last added to the title (for a series an episode), otherwise the title creation
        "added" => {
            format!(" ORDER BY COALESCE(i.content_added_at, i.created_at) {dir}, i.id {dir}")
        }
        "rating" => format!(" ORDER BY i.rating IS NULL, i.rating {dir}, i.sort_title, i.id"),
        _ => format!(" ORDER BY i.sort_title {dir}, i.year, i.id"),
    };
    q.push(&order)
        .push(" LIMIT ")
        .push_bind(f.limit)
        .push(" OFFSET ")
        .push_bind(f.offset)
        .push(") page JOIN media_items i ON i.id = page.id")
        .push(&order);
    q.build_query_as().fetch_all(db).await
}

// ---------- images ----------

#[derive(Debug, Clone, FromRow)]
pub struct ImageRow {
    pub id: Uuid,
    pub media_item_id: Uuid,
    pub kind: String,
    pub source_url: Option<String>,
    pub local_path: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub is_primary: bool,
}

pub async fn insert_image(db: impl MySqlExecutor<'_>, i: &ImageRow) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO images (id, media_item_id, kind, source_url, local_path, width, height, is_primary)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(i.id)
    .bind(i.media_item_id)
    .bind(&i.kind)
    .bind(&i.source_url)
    .bind(&i.local_path)
    .bind(i.width)
    .bind(i.height)
    .bind(i.is_primary)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn images(db: impl MySqlExecutor<'_>, item_id: Uuid) -> sqlx::Result<Vec<ImageRow>> {
    sqlx::query_as(
        "SELECT id, media_item_id, kind, source_url, local_path, width, height, is_primary FROM images
         WHERE media_item_id = ? ORDER BY is_primary DESC, kind",
    )
    .bind(item_id)
    .fetch_all(db)
    .await
}

pub async fn image(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<ImageRow>> {
    sqlx::query_as(
        "SELECT id, media_item_id, kind, source_url, local_path, width, height, is_primary FROM images WHERE id = ?",
    )
    .bind(id)
    .fetch_optional(db)
    .await
}

/// Primary images (`is_primary`) for multiple items at once.
pub async fn primary_images(
    db: impl MySqlExecutor<'_>,
    item_ids: &[Uuid],
) -> sqlx::Result<Vec<ImageRow>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT id, media_item_id, kind, source_url, local_path, width, height, is_primary FROM images
         WHERE is_primary AND media_item_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in item_ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

pub async fn delete_images(db: impl MySqlExecutor<'_>, item_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM images WHERE media_item_id = ?")
        .bind(item_id)
        .execute(db)
        .await?;
    Ok(())
}

/// Library index row: (`id`, `kind`, `series`, `season`, `episode`, `end`, `tmdb`, `imdb`).
pub type IndexRow = (
    Uuid,
    String,
    Option<Uuid>,
    Option<i16>,
    Option<i16>,
    Option<i16>,
    Option<i32>,
    Option<String>,
);

/// Movies, series and episodes with a file (for an episode the series via the season) for the extension index.
/// An episode from metadata only (without a file) is not in the index: extensions must not treat it as downloaded.
pub async fn index_rows(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<IndexRow>> {
    sqlx::query_as(
        "SELECT i.id, i.kind,
           CASE WHEN p.kind = 'season' THEN p.parent_id ELSE i.parent_id END,
           i.season_number, i.episode_number, i.episode_number_end, i.tmdb_id, i.imdb_id
         FROM media_items i LEFT JOIN media_items p ON p.id = i.parent_id
         WHERE i.kind IN ('movie', 'series')
            OR (i.kind = 'episode' AND EXISTS (
                  SELECT 1 FROM media_files f WHERE f.media_item_id = i.id AND f.status = 'ok'))",
    )
    .fetch_all(db)
    .await
}

/// Start of a word without its ending for searching ("Bílé" → "Bíl" finds "Bílá", "Vánočního" →
/// "Vánoční"): longer words without the last two characters, medium-length ones without one.
fn word_stem(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    let cut = match chars.len() {
        0..=3 => 0,
        4..=5 => 1,
        _ => 2,
    };
    chars[..chars.len() - cut].iter().collect()
}

/// Recomputes, for a movie or series of item `item_id` (movie, episode), the time of the last added
/// file (the "Recently added" sort).
pub async fn refresh_content_added(
    conn: &mut sqlx::MySqlConnection,
    item_id: Uuid,
) -> sqlx::Result<()> {
    // movie = the item itself, episode → season → series
    let title: Option<Uuid> = sqlx::query_scalar(
        "SELECT COALESCE(p2.id, i.id) FROM media_items i
         LEFT JOIN media_items p1 ON p1.id = i.parent_id
         LEFT JOIN media_items p2 ON p2.id = p1.parent_id
         WHERE i.id = ?",
    )
    .bind(item_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(title) = title else {
        return Ok(());
    };
    let at: Option<OffsetDateTime> = sqlx::query_scalar(
        "SELECT MAX(f.added_at) FROM media_files f
         JOIN media_items i ON i.id = f.media_item_id
         LEFT JOIN media_items s ON s.id = i.parent_id
         WHERE i.id = ? OR s.parent_id = ?",
    )
    .bind(title)
    .bind(title)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query("UPDATE media_items SET content_added_at = ? WHERE id = ?")
        .bind(at)
        .bind(title)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Movies and series by metadata source (`None` = TMDB): (source, movies, series).
pub async fn source_counts(
    db: impl MySqlExecutor<'_>,
) -> sqlx::Result<Vec<(Option<String>, i64, i64)>> {
    sqlx::query_as(
        "SELECT metadata_source, CAST(SUM(kind = 'movie') AS SIGNED), CAST(SUM(kind = 'series') AS SIGNED)
         FROM media_items WHERE kind IN ('movie', 'series') GROUP BY metadata_source",
    )
    .fetch_all(db)
    .await
}

/// Conversion of titles from source `from` to source `to` for titles with an ID in column `id_column`
/// (`tmdb_id`, `imdb_id`). Returns the number converted.
pub async fn convert_source(
    db: impl MySqlExecutor<'_>,
    from: &str,
    to: &str,
    id_column: &str,
) -> sqlx::Result<u64> {
    let column = match id_column {
        "tmdb_id" => "tmdb_id",
        "imdb_id" => "imdb_id",
        _ => return Ok(0),
    };
    Ok(sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE media_items SET metadata_source = ?
         WHERE kind IN ('movie', 'series') AND metadata_source = ? AND {column} IS NOT NULL"
    )))
    .bind(to)
    .bind(from)
    .execute(db)
    .await?
    .rows_affected())
}

#[cfg(test)]
mod search_tests {
    use super::word_stem;

    #[test]
    fn stems_drop_czech_endings() {
        assert_eq!(word_stem("Bílé"), "Bíl");
        assert_eq!(word_stem("Bílá"), "Bíl");
        assert_eq!(word_stem("Vánoční"), "Vánoč");
        assert_eq!(word_stem("Dune"), "Dun");
        assert_eq!(word_stem("Up"), "Up");
    }
}
