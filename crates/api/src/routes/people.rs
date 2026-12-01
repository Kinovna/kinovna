//! People (actors and creators): person page and photo. Details and biography are downloaded from
//! the metadata provider on first open and kept in the DB (refreshed after 30 days),
//! photos are downloaded and resized once and kept on disk.

use std::collections::HashMap;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_db::items;
use kinovna_db::people::{self, ItemCreditRow, PersonDetails, PersonRow};
use kinovna_domain::lang::tmdb_language;
use kinovna_domain::signing::{self, Signature};
use kinovna_extensions::with_timeout;
use serde::Serialize;
use time::{Date, Duration, OffsetDateTime};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::routes::items::{ImageQuery, ItemSummaryDto, summaries};
use crate::services::{i18n, images};
use crate::state::AppState;

pub const TAG: &str = "people";

/// How long the downloaded details and biography of a person stay valid.
const DETAILS_TTL: Duration = Duration::days(30);
/// Default photo width without `?w=`.
const DEFAULT_WIDTH: u32 = 400;

/// Actor in a title.
#[derive(Debug, Serialize, ToSchema)]
pub struct CastDto {
    pub person_id: Uuid,
    pub name: String,
    /// Character, `null` = unknown.
    pub character: Option<String>,
    /// Signed photo address (`&w=` for width), `null` = no photo.
    pub image: Option<String>,
}

/// Creator of a title.
#[derive(Debug, Serialize, ToSchema)]
pub struct CrewDto {
    pub person_id: Uuid,
    pub name: String,
    /// Job per TMDB: `Director`, `Screenplay`, `Writer`, `Story`, `Novel`, `Creator`,
    /// `Original Music Composer`, `Director of Photography`, `Producer` (translated by the client).
    pub job: String,
    pub image: Option<String>,
}

fn image_of(
    state: &AppState,
    person_id: Uuid,
    profile_url: Option<&str>,
    user_id: Uuid,
) -> Option<String> {
    profile_url.map(|_| images::signed_path(state, &images::person_image_path(person_id), user_id))
}

/// Cast and creators of a title for the detail.
pub async fn credits(
    state: &AppState,
    item_id: Uuid,
    user_id: Uuid,
) -> AppResult<(Vec<CastDto>, Vec<CrewDto>)> {
    let rows: Vec<ItemCreditRow> = people::credits_of(state.db(), item_id).await?;
    let mut cast = Vec::new();
    let mut crew = Vec::new();
    for r in rows {
        let image = image_of(state, r.person_id, r.profile_url.as_deref(), user_id);
        if r.kind == "cast" {
            cast.push(CastDto {
                person_id: r.person_id,
                name: r.name,
                character: r.character_name,
                image,
            });
        } else {
            crew.push(CrewDto {
                person_id: r.person_id,
                name: r.name,
                job: r.job,
                image,
            });
        }
    }
    Ok((cast, crew))
}

/// Person's role in a title.
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonRoleDto {
    /// `cast` or `crew`
    pub kind: String,
    /// Creator's job (`null` for an actor).
    pub job: Option<String>,
    pub character: Option<String>,
}

/// Library title and what the person did in it (e.g. directing and acting).
#[derive(Debug, Serialize, ToSchema)]
pub struct PersonCreditDto {
    pub item: ItemSummaryDto,
    pub roles: Vec<PersonRoleDto>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PersonDto {
    pub id: Uuid,
    pub name: String,
    pub image: Option<String>,
    /// Biography in the user's language (otherwise English), `null` = the provider does not have it.
    pub biography: Option<String>,
    /// `YYYY-MM-DD`
    pub birthday: Option<String>,
    pub deathday: Option<String>,
    pub place_of_birth: Option<String>,
    /// `Acting`, `Directing`, `Writing`…
    pub known_for: Option<String>,
    pub imdb_id: Option<String>,
    /// ID u poskytovatele metadat (odkaz na TMDB).
    pub tmdb_id: Option<String>,
    /// Movies and series from the library (only those visible to the user's role), newest first.
    pub credits: Vec<PersonCreditDto>,
}

/// `YYYY-MM-DD` → date (invalid or incomplete = `None`).
fn parse_date(s: Option<&str>) -> Option<Date> {
    let mut parts = s?.split('-');
    let year: i32 = parts.next()?.parse().ok()?;
    let month: u8 = parts.next()?.parse().ok()?;
    let day: u8 = parts.next()?.parse().ok()?;
    Date::from_calendar_date(year, time::Month::try_from(month).ok()?, day).ok()
}

fn format_date(d: Option<Date>) -> Option<String> {
    d.map(|d| format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day()))
}

/// Details and biography from the provider, if missing or older than 30 days.
/// An unavailable provider does not break the page (what is stored stays).
async fn refresh_details(state: &AppState, person: &PersonRow, lang: &str) -> AppResult<()> {
    let now = OffsetDateTime::now_utc();
    let fresh = |at: OffsetDateTime| now - at < DETAILS_TTL;
    let bio = people::biography(state.db(), person.id, lang).await?;
    if person.details_at.is_some_and(fresh) && bio.as_ref().is_some_and(|(_, at)| fresh(*at)) {
        return Ok(());
    }
    let Some(provider) = state.extensions().metadata_provider(&person.provider) else {
        return Ok(());
    };
    let tmdb_lang =
        kinovna_extensions::types::Lang(tmdb_language(lang).unwrap_or("en-US").to_owned());
    let details = match with_timeout(
        std::time::Duration::from_secs(20),
        provider.person(&person.provider_id, &tmdb_lang),
    )
    .await
    {
        Ok(d) => d,
        Err(err) => {
            tracing::info!(person = %person.id, error = %err, "person details unavailable");
            return Ok(());
        }
    };
    people::set_details(
        state.db(),
        person.id,
        &PersonDetails {
            name: &details.name,
            profile_url: details.profile_url.as_deref(),
            birthday: parse_date(details.birthday.as_deref()),
            deathday: parse_date(details.deathday.as_deref()),
            place_of_birth: details.place_of_birth.as_deref(),
            known_for: details.known_for.as_deref(),
            imdb_id: details.imdb_id.as_deref(),
        },
        now,
    )
    .await?;
    people::save_biography(
        state.db(),
        person.id,
        lang,
        details.biography.as_deref(),
        now,
    )
    .await?;
    Ok(())
}

/// Person page: details, biography and their titles in the library.
#[utoipa::path(
    get,
    path = "/people/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = PersonDto), (status = 404, body = Problem))
)]
pub async fn person(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<PersonDto>> {
    let lang = i18n::user_language(&state, auth.user_id).await?;
    let before = people::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    refresh_details(&state, &before, &lang).await?;
    let p = people::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    let biography = people::biography(state.db(), id, &lang)
        .await?
        .and_then(|(bio, _)| bio);

    // role by title, in title order (newest first)
    let mut order: Vec<Uuid> = Vec::new();
    let mut roles: HashMap<Uuid, Vec<PersonRoleDto>> = HashMap::new();
    for r in people::credits_of_person(state.db(), id, &auth.content).await? {
        if !roles.contains_key(&r.media_item_id) {
            order.push(r.media_item_id);
        }
        roles
            .entry(r.media_item_id)
            .or_default()
            .push(PersonRoleDto {
                job: (r.kind == "crew").then_some(r.job),
                kind: r.kind,
                character: r.character_name,
            });
    }
    let rows = items::get_many(state.db(), &order).await?;
    let mut by_id: HashMap<Uuid, ItemSummaryDto> = summaries(&state, rows, auth.user_id)
        .await?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let credits = order
        .iter()
        .filter_map(|item_id| {
            Some(PersonCreditDto {
                item: by_id.remove(item_id)?,
                roles: roles.remove(item_id).unwrap_or_default(),
            })
        })
        .collect();
    Ok(Json(PersonDto {
        image: image_of(&state, p.id, p.profile_url.as_deref(), auth.user_id),
        id: p.id,
        name: p.name,
        biography,
        birthday: format_date(p.birthday),
        deathday: format_date(p.deathday),
        place_of_birth: p.place_of_birth,
        known_for: p.known_for,
        imdb_id: p.imdb_id,
        tmdb_id: (p.provider == "tmdb").then_some(p.provider_id),
        credits,
    }))
}

/// Person photo (WebP thumbnail). Signed URL from the detail or a Bearer token.
#[utoipa::path(
    get,
    path = "/people/{id}/image",
    tag = TAG,
    params(("id" = Uuid, Path), ImageQuery),
    responses((status = 200, description = "Image"), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn person_image(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<ImageQuery>,
    headers: HeaderMap,
    user: Option<AuthUser>,
) -> AppResult<Response> {
    let signed = match (q.uid, q.exp, q.sig) {
        (Some(uid), Some(exp), Some(sig)) => signing::verify(
            state.secrets().current().hmac_key(),
            &images::person_image_path(id),
            &Signature { uid, exp, sig },
            OffsetDateTime::now_utc().unix_timestamp(),
        )
        .is_ok(),
        _ => false,
    };
    if !signed && user.is_none() {
        return Err(AppError::Forbidden);
    }
    let person = people::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    let url = person.profile_url.ok_or(AppError::NotFound)?;
    let width = match q.w {
        Some(w) => images::allowed_width(&state, w)
            .ok_or_else(|| AppError::field("w", "width not allowed"))?,
        None => DEFAULT_WIDTH,
    };
    let etag = format!(
        "\"{id}-{width}-{:08x}\"",
        xxhash_rust::xxh3::xxh3_64(url.as_bytes()) as u32
    );
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let path = images::person_thumbnail(&state, id, &url, width).await?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/webp".to_owned()),
            (header::CACHE_CONTROL, "private, max-age=604800".to_owned()),
            (header::ETAG, etag),
        ],
        Body::from(bytes),
    )
        .into_response())
}
