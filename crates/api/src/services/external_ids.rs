//! External title IDs: TMDB and IMDb in `media_items` columns (matching, metadata refresh), other
//! providers (histra, tvdb, trakt, csfd…) in a table. Outwardly one list – API, `ItemRef`
//! for extensions and lookup by any provider.

use std::collections::HashMap;

use kinovna_db::external_ids as db;
use kinovna_db::items::{self, ItemRow};
use kinovna_extensions::types::{ExternalId, ItemKind, ItemRef};
use serde::Serialize;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::library::parse_kind;
use crate::state::AppState;

pub const TMDB: &str = "tmdb";
pub const IMDB: &str = "imdb";

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ExternalIdDto {
    /// `tmdb`, `imdb`, `tvdb`, `trakt`, `histra`, `csfd`…
    pub provider: String,
    pub id: String,
    /// Link to the title at the provider (for known providers).
    pub url: Option<String>,
}

/// Valid provider name: lowercase letters, digits, `-` and `_` (2–32 characters).
pub fn valid_provider(p: &str) -> bool {
    (2..=32).contains(&p.len())
        && p.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// Link to the title at the provider: from the description supplied by the plugin (`capabilities.external_ids`),
/// otherwise for providers known to the core.
pub fn url(state: &AppState, provider: &str, kind: &str, id: &str) -> Option<String> {
    match state.extensions().external_id_spec(provider) {
        Some(spec) => spec.url(kind, id),
        None => builtin_url(provider, kind, id),
    }
}

/// Providers known to the core (TMDB, IMDb, TVDB), and links for older plugin versions
/// ČSFD and Trakt, which do not describe their providers yet.
fn builtin_url(provider: &str, kind: &str, id: &str) -> Option<String> {
    let show = matches!(kind, "series" | "season" | "episode");
    Some(match provider {
        TMDB if show => format!("https://www.themoviedb.org/tv/{id}"),
        TMDB => format!("https://www.themoviedb.org/movie/{id}"),
        IMDB => format!("https://www.imdb.com/title/{id}/"),
        "tvdb" if show => format!("https://thetvdb.com/dereferrer/series/{id}"),
        "tvdb" => format!("https://thetvdb.com/dereferrer/movie/{id}"),
        "csfd" => format!("https://www.csfd.cz/film/{id}/"),
        "trakt" if kind == "episode" => {
            format!("https://trakt.tv/search/trakt/{id}?id_type=episode")
        }
        "trakt" if show => format!("https://trakt.tv/search/trakt/{id}?id_type=show"),
        "trakt" => format!("https://trakt.tv/search/trakt/{id}?id_type=movie"),
        _ => return None,
    })
}

/// All external IDs of an item (`provider`, `ID`), TMDB and IMDb first.
pub async fn of_items(
    state: &AppState,
    rows: &[ItemRow],
) -> AppResult<HashMap<Uuid, Vec<(String, String)>>> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let mut out: HashMap<Uuid, Vec<(String, String)>> = rows
        .iter()
        .map(|r| {
            let mut list = Vec::new();
            if let Some(t) = r.tmdb_id {
                list.push((TMDB.to_owned(), t.to_string()));
            }
            if let Some(i) = &r.imdb_id {
                list.push((IMDB.to_owned(), i.clone()));
            }
            (r.id, list)
        })
        .collect();
    for (item, provider, id) in db::of_items(state.db(), &ids).await? {
        out.entry(item).or_default().push((provider, id));
    }
    Ok(out)
}

pub fn dtos(state: &AppState, row: &ItemRow, list: &[(String, String)]) -> Vec<ExternalIdDto> {
    list.iter()
        .map(|(provider, id)| ExternalIdDto {
            url: url(state, provider, &row.kind, id),
            provider: provider.clone(),
            id: id.clone(),
        })
        .collect()
}

/// Item for extensions with all external IDs.
pub async fn item_ref(state: &AppState, row: &ItemRow) -> AppResult<ItemRef> {
    let ids = of_items(state, std::slice::from_ref(row)).await?;
    let kind = parse_kind(&row.kind).unwrap_or(ItemKind::Movie);
    Ok(ItemRef {
        id: row.id,
        kind,
        title: row.title.clone(),
        year: row.year.map(|y| y as u16),
        season_number: row.season_number.map(|n| n as u16),
        episode_number: row.episode_number.map(|n| n as u16),
        external_ids: ids
            .get(&row.id)
            .into_iter()
            .flatten()
            .map(|(provider, id)| ExternalId {
                provider: provider.clone(),
                kind,
                id: id.clone(),
            })
            .collect(),
    })
}

/// Movie or series by the ID of any provider.
pub async fn find(
    state: &AppState,
    kind: &str,
    provider: &str,
    id: &str,
) -> AppResult<Option<Uuid>> {
    let db = state.db();
    Ok(match provider {
        TMDB => match id.parse::<i32>() {
            Ok(tmdb) => items::find_by_tmdb(db, kind, tmdb).await?.map(|r| r.id),
            Err(_) => None,
        },
        IMDB => items::find_by_imdb(db, kind, id).await?.map(|r| r.id),
        other => db::find(db, kind, other, id).await?,
    })
}

/// Sets (`Some`) or deletes (`None`) an external ID. TMDB changes only by a new match,
/// it can be deleted (a title that TMDB removed: the TMDB refresh is then skipped).
pub async fn set(
    state: &AppState,
    item_id: Uuid,
    provider: &str,
    id: Option<&str>,
) -> AppResult<()> {
    let id = id.map(str::trim).filter(|i| !i.is_empty());
    match provider {
        TMDB if id.is_none() => {
            let mut row = items::get(state.db(), item_id)
                .await?
                .ok_or(AppError::NotFound)?;
            row.tmdb_id = None;
            row.updated_at = OffsetDateTime::now_utc();
            items::update(state.db(), &row).await?;
            Ok(())
        }
        TMDB => Err(AppError::field(
            "external_ids",
            "TMDB id changes through Change match",
        )),
        IMDB => {
            if let Some(i) = id
                && !(i.starts_with("tt")
                    && i.len() > 2
                    && i[2..].bytes().all(|b| b.is_ascii_digit()))
            {
                return Err(AppError::field(
                    "external_ids",
                    "IMDb ID looks like tt1234567",
                ));
            }
            let mut row = items::get(state.db(), item_id)
                .await?
                .ok_or(AppError::NotFound)?;
            row.imdb_id = id.map(str::to_owned);
            row.updated_at = OffsetDateTime::now_utc();
            items::update(state.db(), &row).await?;
            Ok(())
        }
        other if !valid_provider(other) => Err(AppError::field(
            "external_ids",
            format!("invalid provider {other}"),
        )),
        other => {
            match id {
                Some(i) if i.len() > 128 => {
                    return Err(AppError::field("external_ids", "id is too long"));
                }
                Some(i) => {
                    db::set(state.db(), item_id, other, i, OffsetDateTime::now_utc()).await?
                }
                None => db::delete(state.db(), item_id, other).await?,
            }
            Ok(())
        }
    }
}
