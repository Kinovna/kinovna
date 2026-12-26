//! Playback: device capability profiles (server spec 5.9), playback plan (5.10)
//! and direct stream with Range (5.11).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_db::files as db_files;
use kinovna_db::{devices, items, playback as db_playback, users};
use kinovna_domain::permissions::keys;
use kinovna_domain::playback::{
    self as engine, AudioOption, AudioOut, Method as PlayMethod, PlanRequest, SubtitleChoice,
    SubtitleDelivery, VideoOut,
};
use kinovna_domain::profiles::CapabilityProfile;
use kinovna_domain::signing::{self, Signature};
use kinovna_media::hls;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::http_range::{FileMeta, serve};
use crate::routes::items::Versions;
use crate::services::playback::{self as svc, ProfileOrigin};
use crate::services::sources::{self, ext_error};
use crate::services::subtitles::{self, TrackRef};
use crate::services::{external, resume, track_preferences, watch};
use crate::state::AppState;

pub const TAG: &str = "playback";

// ---------- capability profile ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct CapabilitiesDto {
    pub device_id: Uuid,
    pub platform: String,
    pub origin: ProfileOrigin,
    pub profile: CapabilityProfile,
}

/// Device the caller may read and change (their own, or any for an admin).
async fn accessible_device(
    state: &AppState,
    auth: &AuthUser,
    id: Uuid,
) -> AppResult<devices::DeviceRow> {
    devices::get(state.db(), id)
        .await?
        .filter(|d| d.user_id == auth.user_id || auth.can(keys::DEVICES_MANAGE))
        .ok_or(AppError::NotFound)
}

async fn capabilities_dto(
    state: &AppState,
    device: devices::DeviceRow,
) -> AppResult<CapabilitiesDto> {
    let (profile, origin) = svc::device_profile(state, &device).await?;
    Ok(CapabilitiesDto {
        device_id: device.id,
        platform: device.platform,
        origin,
        profile,
    })
}

/// Valid capability profile of a device and its origin.
#[utoipa::path(
    get,
    path = "/devices/{id}/capabilities",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = CapabilitiesDto), (status = 404, body = Problem))
)]
pub async fn get_capabilities(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<CapabilitiesDto>> {
    let device = accessible_device(&state, &auth, id).await?;
    Ok(Json(capabilities_dto(&state, device).await?))
}

/// Saves a device profile (client on registration and change, admin manually, e.g. "this TV has no DTS").
#[utoipa::path(
    put,
    path = "/devices/{id}/capabilities",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = CapabilityProfile,
    responses((status = 200, body = CapabilitiesDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn put_capabilities(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(profile): Json<CapabilityProfile>,
) -> AppResult<Json<CapabilitiesDto>> {
    let device = accessible_device(&state, &auth, id).await?;
    profile
        .validate()
        .map_err(|m| AppError::field("profile", m))?;
    let value = serde_json::to_value(&profile).expect("profile serializes");
    devices::set_capabilities(state.db(), device.id, Some(&value)).await?;
    Ok(Json(capabilities_dto(&state, device).await?))
}

/// Resets the device to the platform's default profile.
#[utoipa::path(
    delete,
    path = "/devices/{id}/capabilities",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = CapabilitiesDto), (status = 404, body = Problem))
)]
pub async fn reset_capabilities(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<CapabilitiesDto>> {
    let device = accessible_device(&state, &auth, id).await?;
    devices::set_capabilities(state.db(), device.id, None).await?;
    Ok(Json(capabilities_dto(&state, device).await?))
}

// ---------- playback plan ----------

#[derive(Debug, Deserialize, ToSchema)]
pub struct PlanRequestDto {
    pub media_item_id: Uuid,
    /// A specific version; otherwise the server picks the best one for the device.
    pub media_file_id: Option<Uuid>,
    /// Defaults to the device from the access token.
    pub device_id: Option<Uuid>,
    /// Audio track index (`stream_index`).
    pub audio_stream: Option<i32>,
    /// `off`, `emb_{media_file_id}_{stream_index}` or `ext_{external_track_id}`. `null` = automatic.
    pub subtitle: Option<String>,
    pub start_ms: Option<i64>,
    /// Player profile the plan is computed for instead of the device profile (e.g. Chromecast
    /// the phone sends playback to). Not stored; the HLS session and progress reports still belong to the
    /// device from the token.
    pub capabilities: Option<CapabilityProfile>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SubtitlePlanDto {
    /// `track_ref` (`emb_{file}_{index}` or `ext_{id}`).
    pub id: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub codec: String,
    /// Format for the client (`webvtt`, `ass`, `srt`, `pgs`, ...).
    pub format: String,
    pub delivery: SubtitleDelivery,
    /// Signed URL of subtitles delivered as a file (`delivery = external`): WebVTT, or ASS
    /// for clients that render it.
    pub url: Option<String>,
    pub is_forced: bool,
    pub is_sdh: bool,
    pub available: bool,
    pub reason: Option<String>,
    pub selected: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PlanDto {
    pub method: PlayMethod,
    pub media_file_id: Uuid,
    /// Signed URL of the stream (direct) or HLS master playlist. `null` = cannot be played.
    pub url: Option<String>,
    /// Signed URL for downloading the original.
    pub download_url: Option<String>,
    /// HLS session (`remux`, `audio_transcode`); terminate with `DELETE /hls/{id}`.
    pub session_id: Option<Uuid>,
    /// Media time at the start of the stream: for HLS the playlist starts at `resume_ms` (and after a seek at the new
    /// position), actual position = `stream_offset_ms` + player time. 0 for direct play.
    pub stream_offset_ms: i64,
    pub container: Option<String>,
    pub video: Option<VideoOut>,
    pub audio: Option<AudioOut>,
    pub audio_options: Vec<AudioOption>,
    pub subtitles: Vec<SubtitlePlanDto>,
    pub duration_ms: Option<i64>,
    pub resume_ms: i64,
    /// Service the resume position comes from (finished watching elsewhere), `null` = from Kinovna.
    pub resume_source: Option<String>,
    pub reasons: Vec<String>,
    /// Episode: the next episode of the series (play next).
    pub next_item_id: Option<Uuid>,
    /// File segments (intro, recap, credits…) from plugins: the client offers skipping.
    /// Times are in media time (for HLS subtract `stream_offset_ms`).
    pub segments: Vec<SegmentDto>,
}

/// Segment in media time.
#[derive(Debug, Serialize, ToSchema)]
pub struct SegmentDto {
    /// `intro`, `recap`, `credits`, `preview`, `commercial`
    pub kind: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

fn parse_subtitle(value: Option<&str>) -> AppResult<SubtitleChoice> {
    match value {
        None => Ok(SubtitleChoice::Auto),
        Some("off") => Ok(SubtitleChoice::Off),
        Some(v) => TrackRef::parse(v)
            .map(|t| SubtitleChoice::Track(t.subtitle_ref()))
            .ok_or_else(|| AppError::field("subtitle", "use off, emb_{file}_{index} or ext_{id}")),
    }
}

/// Decides how to play an item on the device and returns signed URLs.
#[utoipa::path(
    post,
    path = "/playback/plan",
    tag = TAG,
    security(("bearer" = [])),
    request_body = PlanRequestDto,
    responses(
        (status = 200, body = PlanDto),
        (status = 402, body = Problem, description = "Access (subscription) expired"),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "Item has no files"),
        (status = 422, body = Problem)
    )
)]
pub async fn plan(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<PlanRequestDto>,
) -> AppResult<Json<PlanDto>> {
    let subtitle = parse_subtitle(req.subtitle.as_deref())?;
    let item = items::get(state.db(), req.media_item_id)
        .await?
        .ok_or(AppError::NotFound)?;
    crate::routes::items::require_visible(&state, &auth, item.id).await?;
    // access until (subscription): no playback after it expires
    let user = users::get(state.db(), auth.user_id)
        .await?
        .ok_or(AppError::Forbidden)?;
    crate::services::access::require(&state, &user)?;
    // profile parental lock: a locked title only after unlocking with the PIN
    crate::services::profiles::require_unlocked(&state, auth.user_id, item.id).await?;
    // videos playing at once: counted on the device that will report the progress (a phone also for the
    // Chromecast it controls)
    crate::services::stream_limit::start(&state, auth.user_id, auth.device_id).await?;
    let device = accessible_device(&state, &auth, req.device_id.unwrap_or(auth.device_id)).await?;
    let profile = match req.capabilities {
        Some(profile) => {
            profile
                .validate()
                .map_err(|m| AppError::field("capabilities", m))?;
            profile
        }
        None => svc::device_profile(&state, &device).await?.0,
    };

    // subtitles added next to the file are available right at playback
    external::sync_items(&state, &[item.id]).await;
    let versions = Versions::load(&state, &[item.id]).await?;
    if versions.files.is_empty() {
        return Err(AppError::Conflict("item has no files".into()));
    }
    let candidates: Vec<_> = versions
        .files
        .iter()
        .map(|f| svc::candidate(&versions, f))
        .collect();
    let saved = db_playback::state(state.db(), auth.user_id, item.id).await?;
    // track language: last playback of the item → series/movie preference → user setting
    // (profile; without it the interface language)
    let scope = watch::preference_scope(&state, &item).await?;
    let pref = db_playback::preference(state.db(), auth.user_id, scope).await?;
    let (user_audio, subtitle_rule) = track_preferences::resolved(&state, auth.user_id).await?;
    let mut audio_languages: Vec<String> = Vec::new();
    for lang in [
        saved.as_ref().and_then(|s| s.audio_language.clone()),
        pref.as_ref().and_then(|p| p.audio_language.clone()),
    ]
    .into_iter()
    .flatten()
    .chain(user_audio)
    {
        if !audio_languages.contains(&lang) {
            audio_languages.push(lang);
        }
    }
    let subtitle_languages: Vec<String> = pref
        .as_ref()
        .filter(|p| !p.subtitles_off)
        .and_then(|p| p.subtitle_language.clone())
        .into_iter()
        .collect();
    // subtitles turned off for the title → the user's setting does not turn them on either
    let mut subtitle_rule = subtitle_rule;
    if pref.as_ref().is_some_and(|p| p.subtitles_off) {
        subtitle_rule.mode = kinovna_domain::playback::SubtitleMode::Off;
    }
    let mut request = PlanRequest {
        file_id: req.media_file_id,
        audio_stream: req.audio_stream,
        subtitle,
        audio_languages,
        subtitle_languages,
        subtitle_rule,
    };
    let policy = svc::transcode_policy(&state.settings().snapshot());
    // without an explicit version: the user's chosen version if the device can play it, otherwise automatic
    let preferred = match req.media_file_id {
        Some(_) => None,
        None => watch::preferred_file(&state, auth.user_id, &item, &versions.files).await?,
    };
    let mut chosen = None;
    if let Some(id) = preferred {
        request.file_id = Some(id);
        chosen = engine::plan(&candidates, &profile, &request, &policy)
            .filter(|p| p.method != PlayMethod::Unsupported);
        request.file_id = None;
    }
    let mut plan = match chosen {
        Some(p) => p,
        None => engine::plan(&candidates, &profile, &request, &policy).ok_or(AppError::NotFound)?,
    };
    // audio conversion loads the server: only with the permission (remux is always allowed)
    if plan.method == PlayMethod::AudioTranscode && !auth.can(keys::PLAYBACK_TRANSCODE) {
        plan.method = PlayMethod::Unsupported;
        plan.reasons.push("transcode_not_allowed".into());
    }
    let file = versions
        .files
        .iter()
        .find(|f| f.id == plan.file_id)
        .expect("plan refers to a loaded file");

    // resume from another device (extension services) if their position is newer
    let remote = match req.start_ms {
        Some(_) => None,
        None => resume::remote(&state, auth.user_id, item.id, saved.as_ref()).await,
    };
    let resume_ms = req
        .start_ms
        .or_else(|| remote.as_ref().map(|r| r.position_ms))
        .or_else(|| saved.as_ref().filter(|s| !s.watched).map(|s| s.position_ms))
        .unwrap_or(0)
        .max(0);
    let (url, session_id, stream_offset_ms) = match plan.method {
        PlayMethod::Direct => (
            Some(svc::signed(
                &state,
                &svc::stream_path(file.id),
                auth.user_id,
            )),
            None,
            0,
        ),
        PlayMethod::Remux | PlayMethod::AudioTranscode => {
            // HLS starts right at the resume position
            let session = svc::start_hls(
                &state,
                &versions,
                file,
                &plan,
                auth.user_id,
                device.id,
                resume_ms,
            )
            .await?;
            let path = svc::hls_path(session.id);
            let query = svc::signature_query(&state, &path, auth.user_id);
            (
                Some(format!("{path}/{}?{query}", hls::MASTER)),
                Some(session.id),
                resume_ms,
            )
        }
        PlayMethod::Unsupported => (None, None, 0),
    };
    let segments = kinovna_db::segments::of_file(state.db(), file.id)
        .await?
        .into_iter()
        .map(|s| SegmentDto {
            kind: s.kind,
            start_ms: s.start_ms,
            end_ms: s.end_ms,
        })
        .collect();
    Ok(Json(PlanDto {
        segments,
        method: plan.method,
        media_file_id: file.id,
        url,
        // download link only with the permission (otherwise the signed URL is not created)
        download_url: auth
            .can(keys::PLAYBACK_DOWNLOAD)
            .then(|| svc::signed(&state, &svc::download_path(file.id), auth.user_id)),
        session_id,
        stream_offset_ms,
        container: file.container.clone(),
        video: plan.video,
        audio: plan.audio,
        audio_options: plan.audio_options,
        subtitles: plan
            .subtitles
            .into_iter()
            .map(|s| SubtitlePlanDto {
                id: TrackRef::new(file.id, s.track).to_string(),
                url: subtitles::url(&state, file.id, &s, auth.user_id),
                language: s.language,
                title: s.title,
                codec: s.codec,
                format: s.format,
                delivery: s.delivery,
                is_forced: s.is_forced,
                is_sdh: s.is_sdh,
                available: s.available,
                reason: s.reason,
                selected: s.selected,
            })
            .collect(),
        duration_ms: file.duration_ms,
        resume_ms,
        resume_source: remote.map(|r| r.source),
        reasons: plan.reasons,
        next_item_id: match watch::next_episode(&state, &item).await? {
            Some(next)
                if kinovna_db::visibility::is_visible(state.db(), next, &auth.content).await? =>
            {
                Some(next)
            }
            _ => None,
        },
    }))
}

// ---------- direct stream ----------

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SignedQuery {
    pub uid: Option<Uuid>,
    pub exp: Option<i64>,
    pub sig: Option<String>,
}

/// Signed URL (for players without headers) or a Bearer token. The user must be active
/// and have valid access (subscription).
pub(crate) async fn authorize(
    state: &AppState,
    path: &str,
    q: SignedQuery,
    user: Option<AuthUser>,
) -> AppResult<Uuid> {
    let user_id = match (q.uid, q.exp, q.sig) {
        (Some(uid), Some(exp), Some(sig)) => {
            signing::verify(
                state.secrets().current().hmac_key(),
                path,
                &Signature { uid, exp, sig },
                OffsetDateTime::now_utc().unix_timestamp(),
            )
            .map_err(|_| AppError::Forbidden)?;
            uid
        }
        _ => user.ok_or(AppError::Forbidden)?.user_id,
    };
    let user = users::get(state.db(), user_id)
        .await?
        .filter(|u| !u.disabled)
        .ok_or(AppError::Forbidden)?;
    crate::services::access::require(state, &user)?;
    Ok(user_id)
}

/// File name for `Content-Disposition` (last segment of the path or URL).
fn file_name(file: &db_files::FileRow) -> String {
    let link_name = crate::services::links::file_name(file);
    let raw = link_name
        .as_deref()
        .or(file.rel_path.as_deref())
        .or(file
            .url
            .as_deref()
            .map(|u| u.split(['?', '#']).next().unwrap_or(u)))
        .and_then(|p| p.rsplit(['/', '\\']).next())
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}.{}", file.id, file.container.as_deref().unwrap_or("bin")));
    // only safe characters in `filename=`, the full name in `filename*`
    raw.replace(['"', '\r', '\n'], "")
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Request from a script in a browser (`fetch`, an MSE player such as movi-player, or a Cast receiver):
/// a redirect to a foreign source would pass only with the target's CORS headers, which service sources
/// do not send. The server therefore serves such a request itself (proxy). Players outside a browser
/// (mpv, ExoPlayer) and `<video src>` have no such header and get the faster redirect.
fn needs_cors(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-mode")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|mode| mode.eq_ignore_ascii_case("cors"))
}

async fn stream_file(
    state: AppState,
    method: Method,
    headers: HeaderMap,
    id: Uuid,
    download: bool,
    user_id: Uuid,
) -> AppResult<Response> {
    let file = db_files::file(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    // a service file is opened with the viewer's account
    let source = sources::resolve_file_as(&state, &file, Some(user_id)).await?;
    if !download
        && file.delivery_mode == "redirect"
        && !needs_cors(&headers)
        && source.transform.is_none()
        && let Some(url) = source.provider.redirect_url(&source.stored)
    {
        let mut res = StatusCode::FOUND.into_response();
        if let Ok(location) = HeaderValue::from_str(&url) {
            res.headers_mut().insert(header::LOCATION, location);
        }
        res.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return Ok(res);
    }
    // Local file: size from disk, not from the DB. After a file is overwritten (another version, copying finished)
    // the old size would cut off the end – the player would get 416 for the MKV index at the end.
    let on_disk = if file.source_kind == sources::LOCAL && source.transform.is_none() {
        sources::revalidate(&source)
            .await
            .ok()
            .and_then(|info| info.size)
    } else {
        None
    };
    let size = match on_disk {
        Some(size) => size,
        None => source
            .plain_size()
            .await
            .map_err(|e| ext_error("source", e))?,
    };
    let etag = format!(
        "\"{}-{size}-{}\"",
        file.id.simple(),
        file.mtime.map_or(0, |m| m.unix_timestamp())
    );
    let meta = FileMeta {
        size,
        content_type: svc::content_type(file.container.as_deref()),
        etag: Some(&etag),
    };
    let mut res = serve(&method, &headers, meta, |span| async move {
        source.open(span).await
    })
    .await;
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-transform"),
    );
    if download {
        let name = file_name(&file);
        let ascii: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let value = format!(
            "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
            percent_encode(&name)
        );
        if let Ok(v) = HeaderValue::from_str(&value) {
            h.insert(header::CONTENT_DISPOSITION, v);
        }
    }
    Ok(res)
}

/// Direct stream souboru s plnou podporou `Range`, `If-Range` a `HEAD`.
/// HTTP sources are proxied (or redirected with `delivery_mode = redirect`), the transform is decoded.
#[utoipa::path(
    get,
    path = "/stream/{id}",
    tag = TAG,
    params(("id" = Uuid, Path), SignedQuery),
    responses(
        (status = 200, description = "Whole file"),
        (status = 206, description = "Requested range"),
        (status = 302, description = "Redirect to the source (delivery_mode = redirect)"),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 416, description = "Range not satisfiable")
    )
)]
pub async fn stream(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<SignedQuery>,
    user: Option<AuthUser>,
) -> AppResult<Response> {
    let user_id = authorize(&state, &svc::stream_path(id), q, user).await?;
    stream_file(state, method, headers, id, false, user_id).await
}

#[derive(Debug, Serialize, ToSchema)]
pub struct DownloadLinkDto {
    /// Signed link to the original (`/stream/{id}/download?…`), valid for the signed URL lifetime.
    pub url: String,
    /// File name the browser saves.
    pub file_name: String,
    pub size: Option<i64>,
}

/// Fresh signed link to download a version's original (web and desktop "Download", #59). Needs the
/// `playback.download` permission; the title must be visible and not locked by the profile's parental lock.
#[utoipa::path(
    post,
    path = "/files/{id}/download-link",
    operation_id = "download_link",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 200, body = DownloadLinkDto),
        (status = 402, body = Problem, description = "Access (subscription) expired"),
        (status = 403, body = Problem),
        (status = 404, body = Problem)
    )
)]
pub async fn download_link(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<DownloadLinkDto>> {
    if !auth.can(keys::PLAYBACK_DOWNLOAD) {
        return Err(AppError::Forbidden);
    }
    let file = db_files::file(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    crate::routes::items::require_visible(&state, &auth, file.media_item_id).await?;
    let user = users::get(state.db(), auth.user_id)
        .await?
        .ok_or(AppError::Forbidden)?;
    crate::services::access::require(&state, &user)?;
    crate::services::profiles::require_unlocked(&state, auth.user_id, file.media_item_id).await?;
    Ok(Json(DownloadLinkDto {
        url: svc::signed(&state, &svc::download_path(file.id), auth.user_id),
        file_name: file_name(&file),
        size: file.plain_size.or(file.size),
    }))
}

/// Original for download (`Content-Disposition: attachment`), e.g. for offline playback.
#[utoipa::path(
    get,
    path = "/stream/{id}/download",
    tag = TAG,
    params(("id" = Uuid, Path), SignedQuery),
    responses(
        (status = 200, description = "Whole file"),
        (status = 206, description = "Requested range"),
        (status = 403, body = Problem),
        (status = 404, body = Problem)
    )
)]
pub async fn download(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Query(q): Query<SignedQuery>,
    user: Option<AuthUser>,
) -> AppResult<Response> {
    let user_id = authorize(&state, &svc::download_path(id), q, user).await?;
    stream_file(state, method, headers, id, true, user_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinovna_domain::playback::SubtitleRef;

    #[test]
    fn script_requests_are_proxied() {
        let mut headers = HeaderMap::new();
        assert!(!needs_cors(&headers), "mpv, ExoPlayer");
        headers.insert("sec-fetch-mode", HeaderValue::from_static("no-cors"));
        assert!(!needs_cors(&headers), "<video src>");
        headers.insert("sec-fetch-mode", HeaderValue::from_static("cors"));
        assert!(needs_cors(&headers), "fetch in a browser");
    }

    #[test]
    fn subtitle_refs_round_trip() {
        let file = Uuid::from_u128(7);
        let ext = Uuid::from_u128(9);
        for r in [SubtitleRef::Embedded(3), SubtitleRef::External(ext)] {
            let s = TrackRef::new(file, r).to_string();
            assert_eq!(parse_subtitle(Some(&s)).unwrap(), SubtitleChoice::Track(r));
        }
        assert_eq!(parse_subtitle(None).unwrap(), SubtitleChoice::Auto);
        assert_eq!(parse_subtitle(Some("off")).unwrap(), SubtitleChoice::Off);
        assert!(parse_subtitle(Some("emb_x")).is_err());
        assert!(parse_subtitle(Some("ext_nope")).is_err());
    }

    #[test]
    fn download_names_are_header_safe() {
        assert_eq!(percent_encode("Duna 2.mkv"), "Duna%202.mkv");
        assert_eq!(percent_encode("č"), "%C4%8D");
    }
}
