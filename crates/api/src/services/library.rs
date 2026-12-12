//! Library items: creation from metadata (movie, series with seasons and episodes), rematch,
//! background images and helper conversions (server specification 5.5.1, 5.5.3).

use std::time::Duration;

use futures_util::future::join_all;
use kinovna_db::external_ids;
use kinovna_db::items::{self, ItemRow};
use kinovna_db::people::{self, NewCredit};
use kinovna_db::translations::{self, TranslationRow};
use kinovna_domain::lang::LANGUAGES;
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::metadata::{CreditKind, ImageKind, ItemMetadata};
use kinovna_extensions::types::{ExternalId, ItemKind, Lang};
use kinovna_extensions::{ExtError, with_timeout};
use sqlx::MySqlConnection;
use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::external_ids::IMDB;
use crate::services::images;
use crate::state::AppState;

pub const TMDB: &str = "tmdb";
const METADATA_TIMEOUT: Duration = Duration::from_secs(180);

pub fn kind_str(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Movie => "movie",
        ItemKind::Series => "series",
        ItemKind::Season => "season",
        ItemKind::Episode => "episode",
    }
}

pub fn parse_kind(s: &str) -> Option<ItemKind> {
    match s {
        "movie" => Some(ItemKind::Movie),
        "series" => Some(ItemKind::Series),
        "season" => Some(ItemKind::Season),
        "episode" => Some(ItemKind::Episode),
        _ => None,
    }
}

/// Sort title without a leading English article.
pub fn sort_title(title: &str) -> String {
    let lower = title.trim().to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = lower.strip_prefix(article)
            && !rest.is_empty()
        {
            return rest.to_owned();
        }
    }
    lower
}

pub fn new_item(
    kind: ItemKind,
    parent_id: Option<Uuid>,
    title: &str,
    now: OffsetDateTime,
) -> ItemRow {
    ItemRow {
        id: Uuid::now_v7(),
        kind: kind_str(kind).to_owned(),
        parent_id,
        title: title.to_owned(),
        original_title: None,
        sort_title: Some(sort_title(title)),
        year: None,
        season_number: None,
        episode_number: None,
        episode_number_end: None,
        overview: None,
        runtime_minutes: None,
        genres: None,
        tmdb_id: None,
        imdb_id: None,
        age_rating: None,
        adult: false,
        rating: None,
        rating_votes: None,
        metadata_locked: false,
        created_at: now,
        updated_at: now,
    }
}

fn metadata_error(err: ExtError) -> AppError {
    match err {
        ExtError::NotFound => AppError::field("tmdb_id", "title does not exist at the source"),
        ExtError::NotConfigured(m) | ExtError::Unauthorized(m) => AppError::Unavailable(m),
        other => AppError::Unavailable(other.to_string()),
    }
}

pub fn tmdb_lang(state: &AppState) -> Lang {
    Lang(state.settings().snapshot().str(keys::TMDB_LANGUAGE))
}

/// Title ID at TMDB.
pub fn tmdb_ref(kind: ItemKind, tmdb_id: i32) -> ExternalId {
    ExternalId {
        provider: TMDB.into(),
        kind,
        id: tmdb_id.to_string(),
    }
}

/// Title metadata from a source (`id.provider`: TMDB or a plugin source, e.g. IMDb).
pub async fn fetch_metadata(state: &AppState, id: &ExternalId) -> AppResult<ItemMetadata> {
    let provider = state
        .extensions()
        .metadata_provider(&id.provider)
        .ok_or_else(|| {
            AppError::Unavailable(format!("metadata source {} is not available", id.provider))
        })?;
    with_timeout(METADATA_TIMEOUT, provider.fetch(id, &tmdb_lang(state)))
        .await
        .map_err(metadata_error)
}

/// Title with the same source ID that is already in the library (TMDB and IMDb in columns, other
/// sources in the external IDs table).
pub async fn find_by_source(
    db: impl sqlx::MySqlExecutor<'_>,
    id: &ExternalId,
) -> AppResult<Option<ItemRow>> {
    let kind = kind_str(id.kind);
    Ok(match id.provider.as_str() {
        TMDB => match id.id.parse::<i32>() {
            Ok(tmdb) => items::find_by_tmdb(db, kind, tmdb).await?,
            Err(_) => None,
        },
        IMDB => items::find_by_imdb(db, kind, &id.id).await?,
        other => items::find_by_external(db, kind, other, &id.id).await?,
    })
}

/// Title ID at the source `provider` (TMDB and IMDb from columns, others from the external IDs table).
/// Where a title is refreshed from: TMDB (default) or its metadata source (built-in or from a plugin)
/// and the ID there. `None` = cannot be refreshed (the title has no ID at the source, the source is unavailable, or it is a
/// copy from another server, e.g. Jellyfin, which the refresh does not change).
pub async fn refresh_ref(
    state: &AppState,
    item: &ItemRow,
    kind: ItemKind,
) -> AppResult<Option<ExternalId>> {
    let source = items::metadata_source(state.db(), item.id)
        .await?
        .unwrap_or_else(|| TMDB.to_owned());
    if state.extensions().metadata_provider(&source).is_none() {
        return Ok(None);
    }
    source_ref(state, item, kind, &source).await
}

pub async fn source_ref(
    state: &AppState,
    item: &ItemRow,
    kind: ItemKind,
    provider: &str,
) -> AppResult<Option<ExternalId>> {
    let id = match provider {
        TMDB => item.tmdb_id.map(|t| t.to_string()),
        IMDB => item.imdb_id.clone(),
        other => external_ids::get(state.db(), item.id, other).await?,
    };
    Ok(id.map(|id| ExternalId {
        provider: provider.to_owned(),
        kind,
        id,
    }))
}

/// Saves the title ID at the source and other IDs the source knows, except TMDB and IMDb (those are in
/// the item columns). A provider with an invalid name is skipped.
async fn store_source_ids(
    conn: &mut MySqlConnection,
    item_id: Uuid,
    meta: &ItemMetadata,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    for id in std::iter::once(&meta.external_id).chain(&meta.other_ids) {
        let provider = id.provider.as_str();
        if matches!(provider, TMDB | IMDB)
            || !crate::services::external_ids::valid_provider(provider)
            || id.id.trim().is_empty()
        {
            continue;
        }
        external_ids::set(&mut *conn, item_id, provider, id.id.trim(), now).await?;
    }
    Ok(())
}

/// Metadata in all interface languages, each language without fallback fill-in (the fallback chain
/// is applied only on display). A language that cannot be downloaded is only logged.
pub async fn fetch_translations(
    state: &AppState,
    id: &ExternalId,
) -> Vec<(&'static str, ItemMetadata)> {
    // translations per language only for a source that has texts in multiple languages (TMDB, a plugin
    // with `languages`); others have texts in one language
    let Some(provider) = state
        .extensions()
        .metadata_provider(&id.provider)
        .filter(|p| p.per_language())
    else {
        return Vec::new();
    };
    let id = id.clone();
    let fetches = LANGUAGES.iter().map(|(code, tmdb_lang)| {
        let provider = provider.clone();
        let id = id.clone();
        async move {
            let lang = Lang((*tmdb_lang).into());
            let result = with_timeout(METADATA_TIMEOUT, provider.fetch_exact(&id, &lang)).await;
            (*code, result)
        }
    });
    join_all(fetches)
        .await
        .into_iter()
        .filter_map(|(code, result)| match result {
            Ok(meta) => Some((code, meta)),
            Err(err) => {
                tracing::warn!(id = %id.id, language = code, error = %err, "translation fetch failed");
                None
            }
        })
        .collect()
}

fn non_empty(s: &Option<String>) -> Option<String> {
    s.as_ref().filter(|v| !v.trim().is_empty()).cloned()
}

fn translation(
    item_id: Uuid,
    lang: &str,
    title: &str,
    overview: &Option<String>,
) -> TranslationRow {
    TranslationRow {
        media_item_id: item_id,
        language: lang.to_owned(),
        title: Some(title.to_owned()).filter(|t| !t.trim().is_empty()),
        overview: non_empty(overview),
        genres: None,
    }
}

/// Saves title translations and, for a series, also of seasons and episodes (by numbers). Locked items
/// are overwritten only with `overwrite_locked` (manual rematch).
pub async fn store_translations(
    conn: &mut MySqlConnection,
    item: &ItemRow,
    langs: &[(&'static str, ItemMetadata)],
    overwrite_locked: bool,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    if !item.metadata_locked || overwrite_locked {
        for (lang, m) in langs {
            let mut t = translation(item.id, lang, &m.title, &m.overview);
            t.genres = Some(Json(m.genres.clone())).filter(|g| !g.0.is_empty());
            translations::upsert(&mut *conn, &t, now).await?;
        }
    }
    if item.kind != "series" {
        return Ok(());
    }
    for season in items::children(&mut *conn, item.id).await? {
        let episodes = items::children(&mut *conn, season.id).await?;
        for (lang, m) in langs {
            let Some(sm) = m
                .seasons
                .iter()
                .find(|s| Some(s.season_number as i16) == season.season_number)
            else {
                continue;
            };
            if !season.metadata_locked || overwrite_locked {
                let t = translation(season.id, lang, &sm.title, &sm.overview);
                translations::upsert(&mut *conn, &t, now).await?;
            }
            for episode in &episodes {
                if episode.metadata_locked && !overwrite_locked {
                    continue;
                }
                let Some(em) = sm
                    .episodes
                    .iter()
                    .find(|e| Some(e.episode_number as i16) == episode.episode_number)
                else {
                    continue;
                };
                let t = translation(episode.id, lang, &em.title, &em.overview);
                translations::upsert(&mut *conn, &t, now).await?;
            }
        }
    }
    Ok(())
}

/// Saves the title's cast and creators (people are matched by the provider ID).
async fn store_credits(
    tx: &mut MySqlConnection,
    item_id: Uuid,
    meta: &ItemMetadata,
    now: OffsetDateTime,
) -> AppResult<()> {
    let provider = meta.external_id.provider.as_str();
    let mut credits = Vec::with_capacity(meta.credits.len());
    for c in &meta.credits {
        let person_id = people::upsert(
            &mut *tx,
            provider,
            &c.person.id,
            &c.person.name,
            c.person.profile_url.as_deref(),
            now,
        )
        .await?;
        credits.push(NewCredit {
            person_id,
            kind: match c.kind {
                CreditKind::Cast => "cast",
                CreditKind::Crew => "crew",
            },
            job: c.job.clone().unwrap_or_default(),
            character: c.character.clone(),
            order: c.order,
        });
    }
    people::replace_credits(tx, item_id, &credits).await?;
    Ok(())
}

/// Overwrites item fields with metadata (title, year, description, genres, IDs).
fn apply_metadata(row: &mut ItemRow, m: &ItemMetadata, now: OffsetDateTime) {
    row.title = m.title.clone();
    row.sort_title = Some(sort_title(&m.title));
    row.original_title = m.original_title.clone();
    row.year = m.year.map(|y| y as i16);
    row.overview = m.overview.clone();
    row.runtime_minutes = m.runtime_minutes.map(|r| r as i16);
    // rating from the provider; when it does not know one, a manually entered one is kept
    row.age_rating = m.age_rating.or(row.age_rating);
    // for adults: from the provider the flag is only added (a manual mark is not cancelled by a refresh)
    row.adult = row.adult || m.adult;
    if m.rating.is_some() {
        row.rating = m.rating;
        row.rating_votes = m.rating_votes;
    }
    row.genres = Some(Json(m.genres.clone()));
    let other = |provider: &str| {
        m.other_ids
            .iter()
            .find(|i| i.provider == provider)
            .map(|i| i.id.clone())
    };
    let own =
        |provider: &str| (m.external_id.provider == provider).then(|| m.external_id.id.clone());
    if m.external_id.provider == TMDB {
        // TMDB is authoritative for the IMDb ID too (a different title = a different IMDb ID, or none)
        row.tmdb_id = m.external_id.id.parse().ok();
        row.imdb_id = other(IMDB);
    } else {
        // title from another source: the IDs the source knows; others remain
        if let Some(tmdb) = other(TMDB).and_then(|t| t.parse().ok()) {
            row.tmdb_id = Some(tmdb);
        }
        if let Some(imdb) = own(IMDB).or_else(|| other(IMDB)) {
            row.imdb_id = Some(imdb);
        }
    }
    row.updated_at = now;
}

/// Creates or updates the seasons and episodes of a series from metadata. Locked items
/// are overwritten only with `overwrite_locked` (manual rematch).
pub async fn sync_series(
    conn: &mut MySqlConnection,
    series: &ItemRow,
    meta: &ItemMetadata,
    overwrite_locked: bool,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    let seasons = items::children(&mut *conn, series.id).await?;
    for sm in &meta.seasons {
        let number = sm.season_number as i16;
        let mut season = match seasons.iter().find(|s| s.season_number == Some(number)) {
            Some(s) => s.clone(),
            None => {
                let mut s = new_item(ItemKind::Season, Some(series.id), &sm.title, now);
                s.season_number = Some(number);
                s.sort_title = Some(format!("{number:04}"));
                items::insert(&mut *conn, &s).await?;
                s
            }
        };
        if !season.metadata_locked || overwrite_locked {
            season.title = sm.title.clone();
            season.overview = sm.overview.clone();
            season.updated_at = now;
            items::update(&mut *conn, &season).await?;
        }
        let episodes = items::children(&mut *conn, season.id).await?;
        for em in &sm.episodes {
            let n = em.episode_number as i16;
            match episodes.iter().find(|e| e.episode_number == Some(n)) {
                Some(e) if e.metadata_locked && !overwrite_locked => {}
                Some(e) => {
                    let mut e = e.clone();
                    e.title = em.title.clone();
                    e.sort_title = Some(format!("{n:04}"));
                    e.overview = em.overview.clone();
                    e.runtime_minutes = em.runtime_minutes.map(|r| r as i16);
                    e.year = em
                        .air_date
                        .as_deref()
                        .and_then(|d| d.get(..4))
                        .and_then(|y| y.parse().ok());
                    e.updated_at = now;
                    items::update(&mut *conn, &e).await?;
                    items::set_air_date(&mut *conn, e.id, air_date(em.air_date.as_deref())).await?;
                }
                None => {
                    let mut e = new_item(ItemKind::Episode, Some(season.id), &em.title, now);
                    e.season_number = Some(number);
                    e.episode_number = Some(n);
                    e.sort_title = Some(format!("{n:04}"));
                    e.overview = em.overview.clone();
                    e.runtime_minutes = em.runtime_minutes.map(|r| r as i16);
                    e.year = em
                        .air_date
                        .as_deref()
                        .and_then(|d| d.get(..4))
                        .and_then(|y| y.parse().ok());
                    items::insert(&mut *conn, &e).await?;
                    items::set_air_date(&mut *conn, e.id, air_date(em.air_date.as_deref())).await?;
                }
            }
        }
    }
    Ok(())
}

/// Date `YYYY-MM-DD` (also with a time after it, as Jellyfin sends it).
pub fn air_date(value: Option<&str>) -> Option<time::Date> {
    let mut parts = value?.get(..10)?.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    time::Date::from_calendar_date(year, time::Month::try_from(month).ok()?, day).ok()
}

/// Source for filling in series episodes: its metadata source, otherwise TMDB, otherwise IMDb (for a copy
/// from another server, e.g. Jellyfin, whose plugin does not fill in new episodes).
async fn episode_source(state: &AppState, series: &ItemRow) -> AppResult<Option<ExternalId>> {
    let source = items::metadata_source(state.db(), series.id)
        .await?
        .unwrap_or_else(|| TMDB.to_owned());
    if state.extensions().metadata_provider(&source).is_some()
        && let Some(id) = source_ref(state, series, ItemKind::Series, &source).await?
    {
        return Ok(Some(id));
    }
    for provider in [TMDB, IMDB] {
        if state.extensions().metadata_provider(provider).is_some()
            && let Some(id) = source_ref(state, series, ItemKind::Series, provider).await?
        {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Season and episode names without metadata in the server's default language.
fn numbered_titles(state: &AppState, season: u16, episode: u16) -> (String, String) {
    match crate::services::i18n::default_language(state).as_str() {
        "cs" => (format!("Řada {season}"), format!("Epizoda {episode}")),
        "sk" => (format!("Séria {season}"), format!("Epizóda {episode}")),
        _ => (format!("Season {season}"), format!("Episode {episode}")),
    }
}

/// Missing episode of a clear series (file `S01E05` in the series folder, which the metadata
/// does not have): creates it (and the season if needed) from the metadata of the series source, and when the source does not have it,
/// with the number only. Other episodes and the series metadata are not changed.
pub async fn ensure_episode(
    state: &AppState,
    series: &ItemRow,
    season: u16,
    episode: u16,
) -> AppResult<ItemRow> {
    let meta = match episode_source(state, series).await? {
        Some(id) => fetch_metadata(state, &id).await.ok(),
        None => None,
    };
    let season_meta = meta
        .as_ref()
        .and_then(|m| m.seasons.iter().find(|s| s.season_number == season));
    let episode_meta =
        season_meta.and_then(|s| s.episodes.iter().find(|e| e.episode_number == episode));
    let (season_title, episode_title) = numbered_titles(state, season, episode);
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let season_row = match items::children(&mut *tx, series.id)
        .await?
        .into_iter()
        .find(|c| c.kind == "season" && c.season_number == Some(season as i16))
    {
        Some(row) => row,
        None => {
            let title = season_meta
                .map(|s| s.title.clone())
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(season_title);
            let mut row = new_item(ItemKind::Season, Some(series.id), &title, now);
            row.season_number = Some(season as i16);
            row.sort_title = Some(format!("{season:04}"));
            row.overview = season_meta.and_then(|s| s.overview.clone());
            items::insert(&mut *tx, &row).await?;
            row
        }
    };
    if let Some(existing) = items::children(&mut *tx, season_row.id)
        .await?
        .into_iter()
        .find(|c| c.episode_number == Some(episode as i16))
    {
        return Ok(existing);
    }
    let title = episode_meta
        .map(|e| e.title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(episode_title);
    let mut row = new_item(ItemKind::Episode, Some(season_row.id), &title, now);
    row.season_number = Some(season as i16);
    row.episode_number = Some(episode as i16);
    row.sort_title = Some(format!("{episode:04}"));
    row.overview = episode_meta.and_then(|e| e.overview.clone());
    row.runtime_minutes = episode_meta.and_then(|e| e.runtime_minutes.map(|r| r as i16));
    items::insert(&mut *tx, &row).await?;
    if let Some(date) = air_date(episode_meta.and_then(|e| e.air_date.as_deref())) {
        items::set_air_date(&mut *tx, row.id, Some(date)).await?;
    }
    tx.commit().await?;
    if let Some(url) = episode_meta.and_then(|e| e.still_url.clone()) {
        let state = state.clone();
        let id = row.id;
        tokio::spawn(async move { try_download(&state, id, "still", &url).await });
    }
    tracing::info!(series = %series.title, season, episode, from_source = episode_meta.is_some(), "missing episode created for a found file");
    state
        .events()
        .publish(None, EventPayload::ItemUpdated { item_id: series.id });
    Ok(row)
}

/// Creates a movie or series from TMDB. If it already exists (same TMDB ID), returns it (`false`).
pub async fn create_from_tmdb(
    state: &AppState,
    kind: ItemKind,
    tmdb_id: i32,
    user_id: Option<Uuid>,
) -> AppResult<(ItemRow, bool)> {
    create_from_source(state, &tmdb_ref(kind, tmdb_id), user_id).await
}

/// Creates a movie or series from a metadata source (TMDB or a plugin source, e.g. IMDb). If
/// it already exists (same source ID), returns it (`false`). A title from a source other than TMDB has
/// `metadata_source` = that source (the refresh then goes from there).
pub async fn create_from_source(
    state: &AppState,
    id: &ExternalId,
    user_id: Option<Uuid>,
) -> AppResult<(ItemRow, bool)> {
    let kind = id.kind;
    if let Some(existing) = find_by_source(state.db(), id).await? {
        return Ok((existing, false));
    }
    let meta = fetch_metadata(state, id).await?;
    let langs = fetch_translations(state, id).await;
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    // concurrent creation of the same title
    if let Some(existing) = find_by_source(&mut *tx, id).await? {
        return Ok((existing, false));
    }
    let mut row = new_item(kind, None, &meta.title, now);
    apply_metadata(&mut row, &meta, now);
    items::insert(&mut *tx, &row).await?;
    if id.provider != TMDB {
        items::set_metadata_source(&mut *tx, row.id, Some(&id.provider)).await?;
    }
    store_source_ids(&mut tx, row.id, &meta, now).await?;
    store_credits(&mut tx, row.id, &meta, now).await?;
    if kind == ItemKind::Series {
        sync_series(&mut tx, &row, &meta, false, now).await?;
    }
    store_translations(&mut tx, &row, &langs, false, now).await?;
    tx.commit().await?;
    state
        .events()
        .publish(user_id, EventPayload::ItemAdded { item_id: row.id });
    spawn_images(state, row.id, id.clone(), Some(meta), false);
    Ok((row, true))
}

/// TMDB match change: overwrites metadata (even locked, it is an explicit action), for a series
/// fills in seasons and episodes. Files stay on their items.
pub async fn rematch(
    state: &AppState,
    item: ItemRow,
    provider: &str,
    source_id: &str,
    user_id: Uuid,
) -> AppResult<ItemRow> {
    let kind = parse_kind(&item.kind)
        .filter(|k| matches!(k, ItemKind::Movie | ItemKind::Series))
        .ok_or_else(|| {
            AppError::field("tmdb_id", "rematch is only possible for a movie or series")
        })?;
    let id = ExternalId {
        provider: provider.to_owned(),
        kind,
        id: source_id.to_owned(),
    };
    if let Some(other) = find_by_source(state.db(), &id).await?
        && other.id != item.id
    {
        return Err(AppError::Conflict(
            "this title is already in the library as another item".into(),
        ));
    }
    let meta = fetch_metadata(state, &id).await.map_err(|e| match e {
        AppError::Validation(_) => AppError::field(
            "source",
            format!(
                "{} {} no longer has this title (deleted or merged there); use Change match",
                id.provider, id.id
            ),
        ),
        e => e,
    })?;
    let langs = fetch_translations(state, &id).await;
    let now = OffsetDateTime::now_utc();
    let mut row = item;
    apply_metadata(&mut row, &meta, now);
    let mut tx = state.db().begin().await?;
    items::update(&mut *tx, &row).await?;
    // explicit source choice: the title keeps being refreshed from it; it is also saved for TMDB so that sync
    // from another server (Jellyfin) does not overwrite it
    items::set_metadata_source(&mut *tx, row.id, Some(provider)).await?;
    store_source_ids(&mut tx, row.id, &meta, now).await?;
    store_credits(&mut tx, row.id, &meta, now).await?;
    if kind == ItemKind::Series {
        sync_series(&mut tx, &row, &meta, true, now).await?;
    }
    store_translations(&mut tx, &row, &langs, true, now).await?;
    tx.commit().await?;
    state
        .events()
        .publish(Some(user_id), EventPayload::ItemUpdated { item_id: row.id });
    spawn_images(state, row.id, id, Some(meta), false);
    Ok(row)
}

/// Metadata refresh from the title's source (scheduled job or manual action): new seasons and episodes,
/// translations, missing images. Locked fields are not overwritten. Items without a source ID and copies
/// from another server are skipped.
pub async fn refresh(state: &AppState, item_id: Uuid) -> AppResult<()> {
    let Some(item) = items::get(state.db(), item_id).await? else {
        return Ok(());
    };
    let Some(kind) =
        parse_kind(&item.kind).filter(|k| matches!(k, ItemKind::Movie | ItemKind::Series))
    else {
        return Ok(());
    };
    let Some(id) = refresh_ref(state, &item, kind).await? else {
        if kind == ItemKind::Series {
            spawn_frame_stills(state, item.id);
        }
        return Ok(());
    };
    let meta = fetch_metadata(state, &id).await?;
    let langs = fetch_translations(state, &id).await;
    let now = OffsetDateTime::now_utc();
    let mut row = item;
    let mut tx = state.db().begin().await?;
    if !row.metadata_locked {
        apply_metadata(&mut row, &meta, now);
        items::update(&mut *tx, &row).await?;
    }
    store_source_ids(&mut tx, row.id, &meta, now).await?;
    // cast is refreshed even for locked metadata (the lock protects manually edited texts)
    store_credits(&mut tx, row.id, &meta, now).await?;
    if kind == ItemKind::Series {
        sync_series(&mut tx, &row, &meta, false, now).await?;
    }
    store_translations(&mut tx, &row, &langs, false, now).await?;
    tx.commit().await?;
    state
        .events()
        .publish(None, EventPayload::ItemUpdated { item_id: row.id });
    spawn_images(state, row.id, id, Some(meta), true);
    Ok(())
}

/// Background image download (if `images.auto_download` is enabled).
pub fn spawn_images(
    state: &AppState,
    item_id: Uuid,
    id: ExternalId,
    meta: Option<ItemMetadata>,
    only_missing: bool,
) {
    if !state.settings().snapshot().bool(keys::IMAGES_AUTO_DOWNLOAD) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = download_images(&state, item_id, &id, meta, only_missing).await {
            tracing::warn!(%item_id, error = %err, "image download failed");
        }
    });
}

async fn download_images(
    state: &AppState,
    item_id: Uuid,
    id: &ExternalId,
    meta: Option<ItemMetadata>,
    only_missing: bool,
) -> AppResult<()> {
    let Some(provider) = state.extensions().metadata_provider(&id.provider) else {
        return Ok(());
    };
    let refs = with_timeout(METADATA_TIMEOUT, provider.images(id))
        .await
        .map_err(metadata_error)?;
    let lang = tmdb_lang(state);
    let short = lang.as_str().split('-').next().unwrap_or("cs").to_owned();
    for (kind, prefer_no_lang) in [
        (ImageKind::Poster, false),
        (ImageKind::Backdrop, true),
        (ImageKind::Logo, false),
    ] {
        // a refresh downloads only missing images (uploaded and previously downloaded ones stay)
        if only_missing && has_image(state, item_id, images::kind_str(kind)).await? {
            continue;
        }
        if let Some(r) = images::pick(&refs, kind, &short, prefer_no_lang) {
            try_download(state, item_id, images::kind_str(kind), &r.url).await;
        }
    }
    // season posters and episode thumbnails
    if let Some(meta) = meta.filter(|m| !m.seasons.is_empty()) {
        for season in items::children(state.db(), item_id).await? {
            let Some(sm) = meta
                .seasons
                .iter()
                .find(|s| Some(s.season_number as i16) == season.season_number)
            else {
                continue;
            };
            if let Some(url) = &sm.poster_url
                && !(only_missing && has_image(state, season.id, "poster").await?)
            {
                try_download(state, season.id, "poster", url).await;
            }
            for episode in items::children(state.db(), season.id).await? {
                let still = sm
                    .episodes
                    .iter()
                    .find(|e| Some(e.episode_number as i16) == episode.episode_number)
                    .and_then(|e| e.still_url.as_ref());
                // a frame taken from the video gives way to a still from the source
                if let Some(url) = still
                    && !(only_missing && has_source_still(state, episode.id).await?)
                {
                    try_download(state, episode.id, "still", url).await;
                }
            }
        }
    }
    if id.kind == ItemKind::Series {
        frame_stills(state, item_id).await?;
    }
    Ok(())
}

/// Episodes the source has no still for get a frame from their video (TMDB has no stills for many
/// episodes, a copy from Jellyfin had its generated ones).
async fn frame_stills(state: &AppState, series_id: Uuid) -> AppResult<()> {
    for season in items::children(state.db(), series_id).await? {
        for episode in items::children(state.db(), season.id).await? {
            if let Err(err) = images::frame_still(state, episode.id).await {
                tracing::warn!(item_id = %episode.id, error = %err, "episode still from the video failed");
            }
        }
    }
    Ok(())
}

/// Background frame stills of a series that is not refreshed from a source (a copy from another server).
fn spawn_frame_stills(state: &AppState, series_id: Uuid) {
    if !state.settings().snapshot().bool(keys::IMAGES_AUTO_DOWNLOAD) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = frame_stills(&state, series_id).await {
            tracing::warn!(%series_id, error = %err, "episode stills from the video failed");
        }
    });
}

/// One unavailable image (TMDB answers 404 for some) must not stop the download of the others.
async fn try_download(state: &AppState, item_id: Uuid, kind: &str, url: &str) {
    if let Err(err) = images::download(state, item_id, kind, url).await {
        tracing::warn!(%item_id, kind, url, error = %err, "image download failed");
    }
}

/// The episode has a still that was not taken from its video.
async fn has_source_still(state: &AppState, item_id: Uuid) -> AppResult<bool> {
    Ok(items::images(state.db(), item_id)
        .await?
        .iter()
        .any(|i| i.kind == "still" && !images::is_frame(i)))
}

async fn has_image(state: &AppState, item_id: Uuid, kind: &str) -> AppResult<bool> {
    Ok(items::images(state.db(), item_id)
        .await?
        .iter()
        .any(|i| i.kind == kind))
}

/// Verifies that `target` is a movie/episode and lies under the item `item` (or is it).
pub async fn check_target(state: &AppState, item: &ItemRow, target_id: Uuid) -> AppResult<ItemRow> {
    let target = items::get(state.db(), target_id)
        .await?
        .ok_or_else(|| AppError::field("target_item_id", "item does not exist"))?;
    if !matches!(target.kind.as_str(), "movie" | "episode") {
        return Err(AppError::field(
            "target_item_id",
            "a file can only be assigned to a movie or episode",
        ));
    }
    let mut cursor = Some(target.clone());
    while let Some(current) = cursor {
        if current.id == item.id {
            return Ok(target);
        }
        cursor = match current.parent_id {
            Some(p) => items::get(state.db(), p).await?,
            None => None,
        };
    }
    Err(AppError::field(
        "target_item_id",
        "item does not belong to this title",
    ))
}

/// Episode of a series by season and number from the file name.
///
/// Exact first. Some series (anime: One Piece, Naruto) have episodes numbered on TMDB
/// continuously across the whole series (season 17 = episodes 693–748), but files number within the season
/// (`S17E34`). When a season starts at a higher number than the file number, it is the Nth episode
/// of the season (S17E34 = 726). A number that exists in the season always takes precedence.
pub fn pick_episode(episodes: &[ItemRow], season: i16, episode: i16) -> Option<&ItemRow> {
    if let Some(exact) = episodes
        .iter()
        .find(|e| e.season_number == Some(season) && e.episode_number == Some(episode))
    {
        return Some(exact);
    }
    let mut in_season: Vec<&ItemRow> = episodes
        .iter()
        .filter(|e| e.season_number == Some(season) && e.episode_number.is_some())
        .collect();
    in_season.sort_by_key(|e| e.episode_number);
    let first = in_season.first()?.episode_number?;
    let index = usize::try_from(episode).ok()?.checked_sub(1)?;
    (episode < first)
        .then(|| in_season.get(index).copied())
        .flatten()
}

#[cfg(test)]
mod pick_episode_tests {
    use super::*;

    fn episode(season: i16, number: i16) -> ItemRow {
        let now = time::OffsetDateTime::now_utc();
        ItemRow {
            id: uuid::Uuid::now_v7(),
            kind: "episode".into(),
            parent_id: None,
            title: String::new(),
            original_title: None,
            sort_title: None,
            year: None,
            season_number: Some(season),
            episode_number: Some(number),
            episode_number_end: None,
            overview: None,
            runtime_minutes: None,
            genres: None,
            tmdb_id: None,
            imdb_id: None,
            age_rating: None,
            adult: false,
            rating: None,
            rating_votes: None,
            metadata_locked: false,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn exact_number_first_then_position_in_absolute_seasons() {
        // regular series and a season with continuous numbering (One Piece S02 = 62–77)
        let list = vec![
            episode(1, 1),
            episode(1, 2),
            episode(2, 62),
            episode(2, 63),
            episode(2, 64),
        ];
        let number = |s, e| pick_episode(&list, s, e).and_then(|i| i.episode_number);
        assert_eq!(number(1, 2), Some(2));
        assert_eq!(number(2, 63), Some(63));
        assert_eq!(number(2, 2), Some(63), "second episode of the season");
        // regular season: a missing number is not inferred, even outside the season range
        assert_eq!(number(1, 3), None);
        assert_eq!(number(2, 4), None);
        assert_eq!(number(3, 1), None);
    }
}
