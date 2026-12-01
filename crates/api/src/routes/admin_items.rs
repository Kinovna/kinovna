//! Manual title adding (server spec 5.5.1, 5.5.3): TMDB search, creating the
//! item, edits, rematch and metadata lock.

use std::collections::HashMap;
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::items::{self, ItemRow};
use kinovna_db::translations::{self, TranslationRow};
use kinovna_domain::lang::{is_supported, short_code};
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::metadata::SearchQuery;
use kinovna_extensions::types::ItemKind;
use kinovna_extensions::{ExtError, with_timeout};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as DbJson;
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::items::{ItemDto, item_dto};
use crate::services::external_ids;
use crate::services::library::{self, TMDB, kind_str, new_item, sort_title, tmdb_lang};
use crate::services::{i18n, images, jobs};
use crate::state::AppState;

use kinovna_extensions::types::ExternalId;

pub const TAG: &str = "admin-library";

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TmdbSearchQuery {
    pub q: String,
    /// `movie` or `tv`
    pub kind: String,
    pub year: Option<u16>,
    /// Metadata source (`tmdb` by default, `imdb`… from plugins, see `/admin/metadata/sources`).
    pub provider: Option<String>,
}

fn default_provider() -> String {
    TMDB.into()
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct TmdbCandidate {
    /// TMDB ID (0 for another source).
    pub tmdb_id: i64,
    /// Metadata source (`tmdb`, `imdb`…).
    #[serde(default = "default_provider")]
    pub provider: String,
    /// Title ID at the source (`438631`, `tt0109830`).
    #[serde(default)]
    pub external_id: String,
    /// `movie` or `series`
    pub kind: String,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub overview: Option<String>,
    pub poster_url: Option<String>,
    /// Item that is already in the library (the UI opens it right away).
    pub existing_item_id: Option<Uuid>,
    /// Link to the title at the source (TMDB, ČSFD, IMDb…), if the core or a plugin knows it.
    #[serde(default)]
    pub url: Option<String>,
}

fn search_kind(kind: &str) -> AppResult<ItemKind> {
    match kind {
        "movie" => Ok(ItemKind::Movie),
        "tv" | "series" => Ok(ItemKind::Series),
        _ => Err(AppError::field("kind", "allowed values: movie, tv")),
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ParseNameQuery {
    /// Name or relative path of a file or folder (`Series/Season 01/S01E02.mkv`).
    pub path: String,
}

/// What the name parser extracted from the path (to prefill the TMDB search).
#[derive(Debug, Serialize, ToSchema)]
pub struct ParsedNameDto {
    pub title: String,
    pub year: Option<u16>,
    /// `movie` or `tv` (episodes and seasons), `null` = not recognized.
    pub kind: Option<String>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
}

/// Parse of a file or folder name by the library parser (same as when adding a source).
#[utoipa::path(
    get,
    path = "/admin/parse-name",
    tag = TAG,
    security(("bearer" = [])),
    params(ParseNameQuery),
    responses((status = 200, body = ParsedNameDto), (status = 404, body = Problem))
)]
pub async fn parse_name(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryAddOrEdit>,
    Query(q): Query<ParseNameQuery>,
) -> AppResult<Json<ParsedNameDto>> {
    let parsed = state
        .extensions()
        .parse_name(q.path.trim())
        .await
        .ok_or(AppError::NotFound)?;
    let kind = parsed.kind_hint.map(|k| match k {
        ItemKind::Movie => "movie",
        _ => "tv",
    });
    Ok(Json(ParsedNameDto {
        title: parsed.title,
        year: parsed.year,
        kind: kind
            .map(str::to_owned)
            .or_else(|| parsed.season.map(|_| "tv".to_owned())),
        season: parsed.season,
        episode: parsed.episode,
    }))
}

/// Title search on TMDB.
#[utoipa::path(
    get,
    path = "/admin/tmdb/search",
    tag = TAG,
    security(("bearer" = [])),
    params(TmdbSearchQuery),
    responses((status = 200, body = Vec<TmdbCandidate>), (status = 503, body = Problem))
)]
pub async fn tmdb_search(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryAddOrEdit>,
    Query(q): Query<TmdbSearchQuery>,
) -> AppResult<Json<Vec<TmdbCandidate>>> {
    let kind = search_kind(&q.kind)?;
    if q.q.trim().is_empty() {
        return Err(AppError::field("q", "enter a search query"));
    }
    let provider = q.provider.as_deref().unwrap_or(TMDB);
    let query = q.q.trim();
    // ID or link to a title (`603`, `tt0133093`, link from TMDB, IMDb, ČSFD…): the title is looked up
    let found = query_id(&state, provider, query);
    let exact = found.as_ref().is_some_and(|f| f.exact);
    let by_id = match &found {
        Some(found) => candidate_by_id(&state, found, kind).await?,
        None => None,
    };
    let mut out: Vec<TmdbCandidate> = by_id.into_iter().collect();
    // a bare number can also be a name ("1917"): search by name as well
    if !exact {
        for c in source_candidates(&state, provider, query, kind, q.year).await? {
            if !out
                .iter()
                .any(|o| o.provider == c.provider && o.external_id == c.external_id)
            {
                out.push(c);
            }
        }
    }
    Ok(Json(out))
}

/// Title ID entered into the search.
struct QueryId {
    provider: String,
    id: String,
    /// Kind from the link (`/tv/`, `/movie/`), otherwise from the search toggle.
    kind: Option<ItemKind>,
    /// Link or `tt…`: title only, no search by name.
    exact: bool,
}

/// Recognizes a title ID in the query: a link to a provider's website (based on the link templates
/// the core or a plugin knows for the provider), an IMDb ID `tt…`, or a bare number for the selected source.
fn query_id(state: &AppState, provider: &str, query: &str) -> Option<QueryId> {
    if query.contains(char::is_whitespace) {
        return None;
    }
    let imdb = |s: &str| {
        let start = s.find("tt")?;
        let digits: String = s[start + 2..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        (digits.len() >= 5).then(|| format!("tt{digits}"))
    };
    if let Some(url) = query
        .strip_prefix("https://")
        .or_else(|| query.strip_prefix("http://"))
        .or_else(|| query.starts_with("www.").then_some(query))
    {
        let (host, path) = url.split_once('/').unwrap_or((url, ""));
        let host = host.trim_start_matches("www.");
        let segments: Vec<&str> = path.split(['/', '?', '#']).collect();
        let kind = if segments.contains(&"tv") {
            Some(ItemKind::Series)
        } else if segments.contains(&"movie") {
            Some(ItemKind::Movie)
        } else {
            None
        };
        // provider by website: link template of the metadata source
        let owner = state
            .extensions()
            .metadata_providers()
            .into_iter()
            .map(|p| p.id().to_owned())
            .find(|p| {
                external_ids::url(state, p, "movie", "1")
                    .and_then(|u| {
                        let rest = u.split_once("://")?.1;
                        Some(
                            rest.split('/')
                                .next()?
                                .trim_start_matches("www.")
                                .to_owned(),
                        )
                    })
                    .is_some_and(|h| h == host)
            })?;
        let id = imdb(path)
            .filter(|_| owner == external_ids::IMDB)
            .or_else(|| {
                segments.iter().find_map(|seg| {
                    let digits: String = seg.chars().take_while(char::is_ascii_digit).collect();
                    (!digits.is_empty()).then_some(digits)
                })
            })?;
        return Some(QueryId {
            provider: owner,
            id,
            kind,
            exact: true,
        });
    }
    if let Some(id) = imdb(query).filter(|id| id.len() == query.len())
        && state
            .extensions()
            .metadata_provider(external_ids::IMDB)
            .is_some()
    {
        return Some(QueryId {
            provider: external_ids::IMDB.to_owned(),
            id,
            kind: None,
            exact: true,
        });
    }
    query.chars().all(|c| c.is_ascii_digit()).then(|| QueryId {
        provider: provider.to_owned(),
        id: query.to_owned(),
        kind: None,
        exact: false,
    })
}

/// Title by source ID as a search candidate (`None` = the source does not know it). Kind from the link,
/// otherwise the selected one, otherwise the other (ČSFD has movies and series under the same address).
async fn candidate_by_id(
    state: &AppState,
    found: &QueryId,
    kind: ItemKind,
) -> AppResult<Option<TmdbCandidate>> {
    let Some(provider) = state.extensions().metadata_provider(&found.provider) else {
        return Ok(None);
    };
    let other = if kind == ItemKind::Movie {
        ItemKind::Series
    } else {
        ItemKind::Movie
    };
    let kinds = match found.kind {
        Some(k) => vec![k],
        None => vec![kind, other],
    };
    for kind in kinds {
        if !provider.supports().contains(&kind) {
            continue;
        }
        let id = ExternalId {
            provider: found.provider.clone(),
            kind,
            id: found.id.clone(),
        };
        let Ok(meta) = with_timeout(
            Duration::from_secs(30),
            provider.fetch(&id, &tmdb_lang(state)),
        )
        .await
        else {
            continue;
        };
        let poster_url = with_timeout(Duration::from_secs(15), provider.images(&id))
            .await
            .ok()
            .and_then(|list| {
                list.into_iter()
                    .find(|i| i.kind == kinovna_extensions::metadata::ImageKind::Poster)
            })
            .map(|i| i.url);
        let existing = library::find_by_source(state.db(), &id).await?;
        return Ok(Some(TmdbCandidate {
            tmdb_id: if found.provider == TMDB {
                found.id.parse().unwrap_or_default()
            } else {
                0
            },
            provider: found.provider.clone(),
            external_id: found.id.clone(),
            kind: kind_str(kind).to_owned(),
            title: meta.title,
            original_title: meta.original_title,
            year: meta.year,
            overview: meta.overview,
            poster_url,
            existing_item_id: existing.map(|i| i.id),
            url: external_ids::url(state, &found.provider, kind_str(kind), &found.id),
        }));
    }
    Ok(None)
}

/// Metadata source for selection in search.
#[derive(Debug, Serialize, ToSchema)]
pub struct MetadataSourceDto {
    /// `tmdb`, `imdb`…
    pub id: String,
    pub name: String,
}

/// Titles imported from another server by a plugin (Jellyfin…): a source that is not a metadata source.
#[derive(Debug, Serialize, ToSchema)]
pub struct CopySourceDto {
    /// Plugin ID (`jellyfin`).
    pub source: String,
    /// Plugin name (for an uninstalled ID).
    pub name: String,
    pub movies: i64,
    pub series: i64,
    /// Plugin is installed and enabled (the copy keeps syncing).
    pub active: bool,
}

/// Copy sources in the library with title counts (conversion to regular titles: `POST …/convert`).
#[utoipa::path(
    get,
    path = "/admin/metadata/copies",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<CopySourceDto>))
)]
pub async fn metadata_copies(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryAddOrEdit>,
) -> AppResult<Json<Vec<CopySourceDto>>> {
    let plugins = kinovna_db::plugins::list(state.db()).await?;
    let mut out = Vec::new();
    for (source, movies, series) in items::source_counts(state.db()).await? {
        let Some(source) = source else { continue };
        if state.extensions().metadata_provider(&source).is_some() || source == TMDB {
            continue;
        }
        let plugin = plugins.iter().find(|p| p.id == source);
        out.push(CopySourceDto {
            name: plugin.map_or_else(|| source.clone(), |p| p.name.clone()),
            active: plugin.is_some_and(|p| p.enabled),
            source,
            movies,
            series,
        });
    }
    Ok(Json(out))
}

/// Result of converting copies to regular titles.
#[derive(Debug, Serialize, ToSchema)]
pub struct ConvertCopiesResult {
    /// Converted to TMDB and to IMDb.
    pub tmdb: u64,
    pub imdb: u64,
    /// Remained copies (no TMDB or IMDb ID, to be matched manually).
    pub kept: i64,
    /// A metadata refresh was started (otherwise it is already running).
    pub refresh_started: bool,
}

/// Converts titles imported by the `source` plugin to regular ones: they keep refreshing from TMDB, otherwise from IMDb
/// by their IDs (locked metadata stays). Then starts a metadata refresh.
#[utoipa::path(
    post,
    path = "/admin/metadata/copies/{source}/convert",
    tag = TAG,
    security(("bearer" = [])),
    params(("source" = String, Path)),
    responses((status = 200, body = ConvertCopiesResult), (status = 404, body = Problem))
)]
pub async fn convert_copies(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryAddOrEdit>,
    Path(source): Path<String>,
) -> AppResult<Json<ConvertCopiesResult>> {
    if source == TMDB || state.extensions().metadata_provider(&source).is_some() {
        return Err(AppError::NotFound);
    }
    let tmdb = items::convert_source(state.db(), &source, TMDB, "tmdb_id").await?;
    let imdb = if state
        .extensions()
        .metadata_provider(external_ids::IMDB)
        .is_some()
    {
        items::convert_source(state.db(), &source, external_ids::IMDB, "imdb_id").await?
    } else {
        0
    };
    let kept = items::source_counts(state.db())
        .await?
        .into_iter()
        .find(|(s, _, _)| s.as_deref() == Some(source.as_str()))
        .map_or(0, |(_, m, s)| m + s);
    if tmdb + imdb == 0 && kept == 0 {
        return Err(AppError::NotFound);
    }
    tracing::info!(
        source,
        tmdb,
        imdb,
        kept,
        "copied titles converted to regular titles"
    );
    let refresh_started = tmdb + imdb > 0
        && crate::services::tasks::start(
            &state,
            crate::services::tasks::REFRESH_METADATA,
            "manual",
        )
        .is_ok();
    Ok(Json(ConvertCopiesResult {
        tmdb,
        imdb,
        kept,
        refresh_started,
    }))
}

/// Metadata sources that can be searched and that a title can be created from (TMDB first).
#[utoipa::path(
    get,
    path = "/admin/metadata/sources",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<MetadataSourceDto>))
)]
pub async fn metadata_sources(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryAddOrEdit>,
) -> Json<Vec<MetadataSourceDto>> {
    // TMDB is the default source: always first
    let mut providers = state.extensions().metadata_providers();
    providers.sort_by_key(|p| p.id() != TMDB);
    Json(
        providers
            .iter()
            .map(|p| MetadataSourceDto {
                id: p.id().to_owned(),
                name: if p.id() == TMDB {
                    "TMDB".into()
                } else {
                    p.name().to_owned()
                },
            })
            .collect(),
    )
}

/// TMDB candidates with a link to an item that is already in the library (search and scan suggestions).
pub async fn tmdb_candidates(
    state: &AppState,
    query: &str,
    kind: ItemKind,
    year: Option<u16>,
) -> AppResult<Vec<TmdbCandidate>> {
    source_candidates(state, TMDB, query, kind, year).await
}

/// Candidates from a metadata source with a link to an item that is already in the library.
pub async fn source_candidates(
    state: &AppState,
    source: &str,
    query: &str,
    kind: ItemKind,
    year: Option<u16>,
) -> AppResult<Vec<TmdbCandidate>> {
    let provider = state
        .extensions()
        .metadata_provider(source)
        .ok_or_else(|| {
            AppError::Unavailable(format!("metadata source {source} is not available"))
        })?;
    let query = SearchQuery {
        query: query.to_owned(),
        kind,
        year,
        lang: tmdb_lang(state),
    };
    let results = with_timeout(Duration::from_secs(30), provider.search(&query))
        .await
        .map_err(|e| match e {
            ExtError::NotConfigured(m) | ExtError::Unauthorized(m) => AppError::Unavailable(m),
            other => AppError::Unavailable(other.to_string()),
        })?;
    let mut existing: HashMap<String, Uuid> = HashMap::new();
    if source == TMDB {
        let ids: Vec<i32> = results
            .iter()
            .filter_map(|r| r.external_id.id.parse().ok())
            .collect();
        for (id, item) in items::existing_tmdb(state.db(), kind_str(kind), &ids).await? {
            existing.insert(id.to_string(), item);
        }
    } else {
        for r in &results {
            if let Some(item) = library::find_by_source(state.db(), &r.external_id).await? {
                existing.insert(r.external_id.id.clone(), item.id);
            }
        }
    }
    Ok(results
        .into_iter()
        .map(|r| {
            let tmdb_id: i64 = if source == TMDB {
                r.external_id.id.parse().unwrap_or_default()
            } else {
                0
            };
            TmdbCandidate {
                existing_item_id: existing.get(&r.external_id.id).copied(),
                tmdb_id,
                provider: source.to_owned(),
                external_id: r.external_id.id.clone(),
                kind: kind_str(kind).to_owned(),
                title: r.title,
                original_title: r.original_title,
                year: r.year,
                overview: r.overview,
                poster_url: r.poster_url,
                url: external_ids::url(state, source, kind_str(kind), &r.external_id.id),
            }
        })
        .collect())
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateItem {
    /// `movie`, `series`; manually also `season`, `episode`
    pub kind: String,
    /// Create from TMDB (movie or series including all seasons and episodes).
    pub tmdb_id: Option<i32>,
    /// Create from another metadata source (`imdb`…) with the title ID there (`tt0109830`).
    pub provider: Option<String>,
    pub external_id: Option<String>,
    /// Manual item without TMDB (home videos, rarities).
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub year: Option<i16>,
    pub overview: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    /// Parent of a manual season (series) or episode (season).
    pub parent_id: Option<Uuid>,
    pub season_number: Option<i16>,
    pub episode_number: Option<i16>,
    pub episode_number_end: Option<i16>,
}

fn check_title(title: &str) -> AppResult<String> {
    let t = title.trim();
    if !(1..=512).contains(&t.chars().count()) {
        return Err(AppError::field("title", "title must be 1–512 characters"));
    }
    Ok(t.to_owned())
}

/// Creates an item from TMDB or manually. An existing title with the same TMDB ID is returned (200).
#[utoipa::path(
    post,
    path = "/admin/items",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateItem,
    responses(
        (status = 201, body = ItemDto, description = "Created"),
        (status = 200, body = ItemDto, description = "Title is already in the library"),
        (status = 422, body = Problem),
        (status = 503, body = Problem, description = "TMDB is unavailable or not configured"),
    )
)]
pub async fn create(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryAdd>,
    Json(req): Json<CreateItem>,
) -> AppResult<(StatusCode, Json<ItemDto>)> {
    let kind = library::parse_kind(&req.kind)
        .ok_or_else(|| AppError::field("kind", "unknown item kind"))?;
    // metadata source: `provider` + `external_id`, or just `tmdb_id` (TMDB)
    let source = match (&req.provider, &req.external_id, req.tmdb_id) {
        (Some(p), Some(id), _) if !id.trim().is_empty() => Some(ExternalId {
            provider: p.clone(),
            kind,
            id: id.trim().to_owned(),
        }),
        (_, _, Some(tmdb_id)) => Some(library::tmdb_ref(kind, tmdb_id)),
        _ => None,
    };
    if let Some(source) = source {
        if !matches!(kind, ItemKind::Movie | ItemKind::Series) {
            return Err(AppError::field(
                "kind",
                "only a movie or series can be created from a metadata source",
            ));
        }
        let (row, created) =
            library::create_from_source(&state, &source, Some(admin.user_id)).await?;
        let status = if created {
            StatusCode::CREATED
        } else {
            StatusCode::OK
        };
        return Ok((
            status,
            Json(item_dto(&state, row, admin.user_id, true).await?),
        ));
    }

    let title = check_title(req.title.as_deref().unwrap_or_default())?;
    let now = OffsetDateTime::now_utc();
    let mut row = new_item(kind, None, &title, now);
    row.original_title = req.original_title.filter(|t| !t.trim().is_empty());
    row.year = req.year;
    row.overview = req.overview;
    row.genres = Some(DbJson(req.genres));
    match kind {
        ItemKind::Movie | ItemKind::Series => {}
        ItemKind::Season | ItemKind::Episode => {
            let expected = if kind == ItemKind::Season {
                "series"
            } else {
                "season"
            };
            let parent_id = req
                .parent_id
                .ok_or_else(|| AppError::field("parent_id", "missing parent item"))?;
            let parent = items::get(state.db(), parent_id)
                .await?
                .filter(|p| p.kind == expected)
                .ok_or_else(|| {
                    AppError::field("parent_id", format!("parent item must be {expected}"))
                })?;
            row.parent_id = Some(parent.id);
            let season = if kind == ItemKind::Season {
                req.season_number
            } else {
                parent.season_number
            };
            row.season_number = Some(
                season.ok_or_else(|| AppError::field("season_number", "missing season number"))?,
            );
            if kind == ItemKind::Episode {
                let n = req
                    .episode_number
                    .ok_or_else(|| AppError::field("episode_number", "missing episode number"))?;
                row.episode_number = Some(n);
                row.episode_number_end = req.episode_number_end.filter(|e| *e > n);
                row.sort_title = Some(format!("{n:04}"));
            } else {
                row.sort_title = Some(format!("{:04}", row.season_number.unwrap_or_default()));
            }
            let siblings = items::children(state.db(), parent.id).await?;
            let duplicate = siblings.iter().any(|s| match kind {
                ItemKind::Season => s.season_number == row.season_number,
                _ => s.episode_number == row.episode_number,
            });
            if duplicate {
                return Err(AppError::Conflict(
                    "an item with this number already exists".into(),
                ));
            }
        }
    }
    items::insert(state.db(), &row).await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemAdded { item_id: row.id },
    );
    Ok((
        StatusCode::CREATED,
        Json(item_dto(&state, row, admin.user_id, true).await?),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateItem {
    pub title: Option<String>,
    pub original_title: Option<String>,
    pub year: Option<i16>,
    pub overview: Option<String>,
    pub runtime_minutes: Option<i16>,
    pub genres: Option<Vec<String>>,
    pub season_number: Option<i16>,
    pub episode_number: Option<i16>,
    pub episode_number_end: Option<i16>,
    pub imdb_id: Option<String>,
    /// External ID by provider (`imdb`, `tvdb`, `histra`…); `null` or empty = delete.
    /// TMDB is changed through rematch; it can be deleted (`"tmdb": null`).
    #[schema(value_type = Option<HashMap<String, Option<String>>>)]
    pub external_ids: Option<std::collections::BTreeMap<String, Option<String>>>,
    /// Text language (`en`, `cs`, `sk`, default = admin's language): name, description and genres are saved
    /// as a translation; in the server's metadata language the default version is changed too.
    pub language: Option<String>,
    /// Lock metadata along with the edit (automatic jobs then will not overwrite the fields).
    pub lock: Option<bool>,
    /// Viewer's minimum age (0–21), `null` = delete the rating; without the field unchanged.
    #[serde(default, deserialize_with = "crate::dto::present")]
    #[schema(value_type = Option<u8>)]
    pub age_rating: Option<Option<u8>>,
    /// Adult content (erotica, porn); without the field unchanged.
    pub adult: Option<bool>,
}

async fn load(state: &AppState, id: Uuid) -> AppResult<ItemRow> {
    items::get(state.db(), id).await?.ok_or(AppError::NotFound)
}

/// Manual edit of item fields.
#[utoipa::path(
    patch,
    path = "/admin/items/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateItem,
    responses((status = 200, body = ItemDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn update(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateItem>,
) -> AppResult<Json<ItemDto>> {
    let mut row = load(&state, id).await?;
    let now = OffsetDateTime::now_utc();
    let base_language = short_code(&state.settings().snapshot().str(keys::TMDB_LANGUAGE));
    // without a language, what the admin sees is edited (their language)
    let language = match req.language {
        Some(l) if !is_supported(&l) => {
            return Err(AppError::field(
                "language",
                "supported languages: en, cs, sk",
            ));
        }
        Some(l) => l,
        None => i18n::user_language(&state, admin.user_id).await?,
    };
    let language = Some(language.as_str());
    let genres = req.genres.map(|g| {
        g.into_iter()
            .map(|x| x.trim().to_owned())
            .filter(|x| !x.is_empty())
            .collect::<Vec<_>>()
    });
    if let Some(lang) = language {
        // translation: empty field = taken from the fallback (sk → cs → en)
        let mut t = translations::of_item(state.db(), id)
            .await?
            .into_iter()
            .find(|t| t.language == lang)
            .unwrap_or(TranslationRow {
                media_item_id: id,
                language: lang.to_owned(),
                title: None,
                overview: None,
                genres: None,
            });
        if let Some(title) = &req.title {
            t.title = Some(title.trim().to_owned()).filter(|t| !t.is_empty());
        }
        if let Some(o) = &req.overview {
            t.overview = Some(o.trim().to_owned()).filter(|o| !o.is_empty());
        }
        if let Some(g) = &genres {
            t.genres = Some(DbJson(g.clone())).filter(|g| !g.0.is_empty());
        }
        translations::upsert(state.db(), &t, now).await?;
    }
    // default version: without a language, or in the server's metadata language
    if language.is_none_or(|l| l == base_language) {
        if let Some(title) = req.title.as_deref().filter(|t| !t.trim().is_empty()) {
            row.title = check_title(title)?;
            if !matches!(row.kind.as_str(), "season" | "episode") {
                row.sort_title = Some(sort_title(&row.title));
            }
        }
        if let Some(o) = req.overview {
            row.overview = Some(o).filter(|o| !o.trim().is_empty());
        }
        if let Some(g) = genres {
            row.genres = Some(DbJson(g));
        }
    }
    if let Some(t) = req.original_title {
        row.original_title = Some(t).filter(|t| !t.trim().is_empty());
    }
    if let Some(imdb) = req.imdb_id {
        let imdb = imdb.trim().to_owned();
        if !imdb.is_empty()
            && !(imdb.starts_with("tt") && imdb[2..].bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(AppError::field("imdb_id", "IMDb ID looks like tt1234567"));
        }
        row.imdb_id = Some(imdb).filter(|i| !i.is_empty());
    }
    if let Some(age) = req.age_rating {
        if age.is_some_and(|a| a > 21) {
            return Err(AppError::field("age_rating", "use 0–21"));
        }
        row.age_rating = age;
    }
    row.adult = req.adult.unwrap_or(row.adult);
    row.year = req.year.or(row.year);
    row.runtime_minutes = req.runtime_minutes.or(row.runtime_minutes);
    row.season_number = req.season_number.or(row.season_number);
    row.episode_number = req.episode_number.or(row.episode_number);
    row.episode_number_end = req.episode_number_end.or(row.episode_number_end);
    row.metadata_locked = req.lock.unwrap_or(row.metadata_locked);
    row.updated_at = now;
    items::update(state.db(), &row).await?;
    for (provider, id) in req.external_ids.unwrap_or_default() {
        external_ids::set(&state, row.id, &provider, id.as_deref()).await?;
    }
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated { item_id: id },
    );
    Ok(Json(item_dto(&state, row, admin.user_id, true).await?))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RefreshQueued {
    /// `null` if the refresh is already queued.
    pub job_id: Option<Uuid>,
}

/// Metadata refresh from the title's source (TMDB, ČSFD…) in the background (for a season and episode the whole series). Locked fields stay.
#[utoipa::path(
    post,
    path = "/admin/items/{id}/refresh",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 202, body = RefreshQueued), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn refresh_item(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
) -> AppResult<(StatusCode, Json<RefreshQueued>)> {
    let mut row = load(&state, id).await?;
    while let Some(parent) = row.parent_id {
        row = load(&state, parent).await?;
    }
    // TMDB or the title's metadata source (ČSFD, IMDb… from a plugin) where the title has an ID
    let kind = crate::services::library::parse_kind(&row.kind);
    let refreshable = match kind {
        Some(kind) => crate::services::library::refresh_ref(&state, &row, kind)
            .await?
            .is_some(),
        None => false,
    };
    if !refreshable {
        return Err(AppError::Conflict(
            "the title has no ID at its metadata source, match it first".into(),
        ));
    }
    let job_id = jobs::enqueue_refresh(&state, row.id).await?;
    Ok((StatusCode::ACCEPTED, Json(RefreshQueued { job_id })))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RefreshAllQueued {
    pub queued: usize,
}

/// Metadata refresh of all titles from TMDB (the `jobs.metadata_refresh_cron` scheduler does the same).
#[utoipa::path(
    post,
    path = "/admin/metadata/refresh",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 202, body = RefreshAllQueued))
)]
pub async fn refresh_all_metadata(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryEdit>,
) -> AppResult<(StatusCode, Json<RefreshAllQueued>)> {
    let queued = jobs::enqueue_refresh_all(&state).await?;
    Ok((StatusCode::ACCEPTED, Json(RefreshAllQueued { queued })))
}

const IMAGE_KINDS: &[&str] = &["poster", "backdrop", "logo", "still"];

/// Upload of a custom image (request body = JPEG, PNG or WebP). Replaces the existing
/// image of the given kind; a TMDB refresh will not overwrite it.
#[utoipa::path(
    put,
    path = "/admin/items/{id}/images/{kind}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), ("kind" = String, Path, description = "poster, backdrop, logo, still")),
    request_body(content = Vec<u8>, content_type = "image/*"),
    responses((status = 200, body = ItemDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn upload_image(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path((id, kind)): Path<(Uuid, String)>,
    body: Bytes,
) -> AppResult<Json<ItemDto>> {
    let row = load(&state, id).await?;
    if !IMAGE_KINDS.contains(&kind.as_str()) {
        return Err(AppError::field(
            "kind",
            "allowed: poster, backdrop, logo, still",
        ));
    }
    images::upload(&state, id, &kind, &body).await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated { item_id: id },
    );
    Ok(Json(item_dto(&state, row, admin.user_id, true).await?))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct Rematch {
    /// TMDB ID (shortcut for `provider = tmdb`).
    pub tmdb_id: Option<i32>,
    /// Metadata source (`tmdb`, `imdb`…) and the title ID there.
    pub provider: Option<String>,
    pub external_id: Option<String>,
}

/// Change of the TMDB match. Overwrites metadata and images, for a series adds seasons and episodes.
/// Files stay assigned.
#[utoipa::path(
    put,
    path = "/admin/items/{id}/match",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = Rematch,
    responses((status = 200, body = ItemDto), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn rematch(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    Json(req): Json<Rematch>,
) -> AppResult<Json<ItemDto>> {
    let row = load(&state, id).await?;
    let (provider, source_id) = match (req.provider, req.external_id, req.tmdb_id) {
        (Some(p), Some(id), _) if !id.trim().is_empty() => (p, id.trim().to_owned()),
        (_, _, Some(tmdb)) => (TMDB.to_owned(), tmdb.to_string()),
        _ => {
            return Err(AppError::field(
                "external_id",
                "choose a title (tmdb_id, or provider and external_id)",
            ));
        }
    };
    let row = library::rematch(&state, row, &provider, &source_id, admin.user_id).await?;
    Ok(Json(item_dto(&state, row, admin.user_id, true).await?))
}

async fn set_lock(
    state: &AppState,
    admin: Uuid,
    id: Uuid,
    locked: bool,
) -> AppResult<Json<ItemDto>> {
    if !items::set_locked(state.db(), id, locked, OffsetDateTime::now_utc()).await? {
        return Err(AppError::NotFound);
    }
    state
        .events()
        .publish(Some(admin), EventPayload::ItemUpdated { item_id: id });
    Ok(Json(
        item_dto(state, load(state, id).await?, admin, true).await?,
    ))
}

/// Lock metadata: no automatic job will overwrite it.
#[utoipa::path(post, path = "/admin/items/{id}/lock", tag = TAG, security(("bearer" = [])), params(("id" = Uuid, Path)), responses((status = 200, body = ItemDto), (status = 404, body = Problem)))]
pub async fn lock(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ItemDto>> {
    set_lock(&state, admin.user_id, id, true).await
}

/// Unlock metadata.
#[utoipa::path(post, path = "/admin/items/{id}/unlock", tag = TAG, security(("bearer" = [])), params(("id" = Uuid, Path)), responses((status = 200, body = ItemDto), (status = 404, body = Problem)))]
pub async fn unlock(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ItemDto>> {
    set_lock(&state, admin.user_id, id, false).await
}

/// Deletes an item from the library including descendants and file records. Files on disk
/// are never deleted.
#[utoipa::path(
    delete,
    path = "/admin/items/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn delete(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryDelete>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    // images of descendants and the item in data_dir
    let mut ids = vec![id];
    for child in items::children(state.db(), id).await? {
        ids.push(child.id);
        ids.extend(
            items::children(state.db(), child.id)
                .await?
                .into_iter()
                .map(|e| e.id),
        );
    }
    if !items::delete(state.db(), id).await? {
        return Err(AppError::NotFound);
    }
    for item_id in ids {
        let _ = tokio::fs::remove_dir_all(
            state
                .config()
                .data_dir
                .join("images")
                .join(item_id.to_string()),
        )
        .await;
    }
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemRemoved { item_id: id },
    );
    Ok(StatusCode::NO_CONTENT)
}
