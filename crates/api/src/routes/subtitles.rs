//! Subtitles and external tracks: signed subtitles for clients (server spec 5.13), subtitles
//! from extensions (`SubtitleProvider`) and compatible audio (`gen_audio`, 5.14).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_db::files::{self as db_files, ExternalTrackRow, FileRow};
use kinovna_db::items;
use kinovna_domain::lang::{fallback_chain, iso639_2};
use kinovna_extensions::subtitle::SubtitleCandidate;
use kinovna_extensions::types::Lang;
use kinovna_media::subtitles::{self as media_subtitles, SubtitleOutput};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, AuthUser, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::playback::{SignedQuery, authorize};
use crate::services::external_ids::item_ref;
use crate::services::subtitles::{self, TrackRef};
use crate::services::{i18n, sidecar};
use crate::state::AppState;

pub const TAG: &str = "subtitles";

/// Subtitles as WebVTT (`.vtt`) or ASS (`.ass`) in UTF-8. Embedded tracks are extracted with ffmpeg,
/// external files in CP1250 / ISO-8859-2 are converted; the result is cached.
#[utoipa::path(
    get,
    path = "/subtitles/{name}",
    tag = TAG,
    params(("name" = String, Path, description = "`{track_ref}.vtt` or `{track_ref}.ass`"), SignedQuery, ShiftQuery),
    responses(
        (status = 200, description = "Subtitle text", content_type = "text/vtt"),
        (status = 400, body = Problem),
        (status = 403, body = Problem),
        (status = 404, body = Problem)
    )
)]
pub async fn subtitle(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(q): Query<SignedQuery>,
    Query(shift): Query<ShiftQuery>,
    user: Option<AuthUser>,
) -> AppResult<Response> {
    let (track, ext) = name.rsplit_once('.').ok_or(AppError::NotFound)?;
    let track = TrackRef::parse(track).ok_or(AppError::NotFound)?;
    let output = SubtitleOutput::from_extension(ext).ok_or(AppError::NotFound)?;
    authorize(&state, &subtitles::path(track, output), q, user).await?;
    let text = subtitles::render(&state, track, output).await?;
    let text = media_subtitles::shift(&text, output, shift.offset_ms.unwrap_or(0).max(0));
    let mut res = text.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(output.content_type()),
    );
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=3600"),
    );
    Ok(res)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ShiftQuery {
    /// Time shift backwards in ms: an HLS stream starts at the plan's `stream_offset_ms` and a player that
    /// does not render subtitles itself (ExoPlayer) counts time from the start of the stream.
    pub offset_ms: Option<i64>,
}

// ---------- subtitles from extensions ----------

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SubtitleCandidateDto {
    /// Extension (`SubtitleProvider`) that offers the subtitles.
    pub provider: String,
    /// Identifier within the extension.
    pub id: String,
    pub lang: String,
    pub title: String,
    pub format: String,
    pub is_forced: bool,
    pub is_sdh: bool,
    /// Match with a specific release (hash, file name).
    pub release_match: bool,
}

impl From<SubtitleCandidate> for SubtitleCandidateDto {
    fn from(c: SubtitleCandidate) -> Self {
        Self {
            provider: c.provider,
            id: c.id,
            lang: c.lang.0,
            title: c.title,
            format: c.format,
            is_forced: c.is_forced,
            is_sdh: c.is_sdh,
            release_match: c.release_match,
        }
    }
}

impl From<SubtitleCandidateDto> for SubtitleCandidate {
    fn from(c: SubtitleCandidateDto) -> Self {
        Self {
            provider: c.provider,
            id: c.id,
            lang: Lang(c.lang),
            title: c.title,
            format: c.format,
            is_forced: c.is_forced,
            is_sdh: c.is_sdh,
            release_match: c.release_match,
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct SearchQuery {
    /// ISO 639-2 languages separated by commas (`cze,slo`); default by the administrator's language.
    pub lang: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProvidersDto {
    /// Installed extensions with subtitles (empty = search is not available).
    pub providers: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExternalTrackCreatedDto {
    pub id: Uuid,
    /// `track_ref` for the playback plan.
    pub track_ref: String,
    pub language: Option<String>,
    pub codec: String,
}

async fn load_file(state: &AppState, id: Uuid) -> AppResult<FileRow> {
    db_files::file(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)
}

/// Extensions that can search subtitles.
#[utoipa::path(
    get,
    path = "/admin/subtitle-providers",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = ProvidersDto))
)]
pub async fn subtitle_providers(
    State(state): State<AppState>,
    _admin: Allowed<perm::SubtitlesAny>,
) -> Json<ProvidersDto> {
    Json(ProvidersDto {
        providers: state
            .extensions()
            .subtitle_providers()
            .iter()
            .map(|p| p.id().to_owned())
            .collect(),
    })
}

/// Searching subtitles for a version across all extensions (`SubtitleProvider`). An unavailable extension
/// is just missing from the result; release matches come first.
#[utoipa::path(
    get,
    path = "/admin/files/{id}/subtitles/search",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), SearchQuery),
    responses((status = 200, body = Vec<SubtitleCandidateDto>), (status = 404, body = Problem))
)]
pub async fn search_subtitles(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::SubtitlesDownload>,
    Path(id): Path<Uuid>,
    Query(q): Query<SearchQuery>,
) -> AppResult<Json<Vec<SubtitleCandidateDto>>> {
    let file = load_file(&state, id).await?;
    let item = items::get(state.db(), file.media_item_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let langs: Vec<Lang> = match q.lang.as_deref().filter(|l| !l.trim().is_empty()) {
        Some(list) => list.split(',').map(|l| Lang(l.trim().to_owned())).collect(),
        None => {
            let user_lang = i18n::user_language(&state, admin.user_id).await?;
            fallback_chain(&user_lang)
                .into_iter()
                .filter_map(|l| iso639_2(l).map(|c| Lang(c.to_owned())))
                .collect()
        }
    };
    let found = subtitles::search(&state, &item_ref(&state, &item).await?, &file, &langs).await;
    Ok(Json(found.into_iter().map(Into::into).collect()))
}

/// Downloads the selected subtitles from an extension and adds them to the version as an external track (in UTF-8).
#[utoipa::path(
    post,
    path = "/admin/files/{id}/subtitles",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = SubtitleCandidateDto,
    responses(
        (status = 201, body = ExternalTrackCreatedDto),
        (status = 400, body = Problem),
        (status = 404, body = Problem),
        (status = 503, body = Problem)
    )
)]
pub async fn download_subtitle(
    State(state): State<AppState>,
    _admin: Allowed<perm::SubtitlesDownload>,
    Path(id): Path<Uuid>,
    Json(candidate): Json<SubtitleCandidateDto>,
) -> AppResult<(StatusCode, Json<ExternalTrackCreatedDto>)> {
    let file = load_file(&state, id).await?;
    let track = subtitles::download(&state, &file, &candidate.into()).await?;
    Ok((StatusCode::CREATED, Json(created(&track))))
}

fn created(track: &ExternalTrackRow) -> ExternalTrackCreatedDto {
    ExternalTrackCreatedDto {
        id: track.id,
        track_ref: TrackRef::External(track.id).to_string(),
        language: track.language.clone(),
        codec: track.codec.clone(),
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UploadQuery {
    /// File name (the format is determined by the extension: srt, ass, ssa, vtt).
    pub name: String,
    /// ISO 639-2 language; without it it is detected from the text.
    pub language: Option<String>,
    #[serde(default)]
    pub forced: bool,
}

/// Upload of subtitles from a computer (body = file). Stored in UTF-8 as an external track of the version.
#[utoipa::path(
    post,
    path = "/admin/files/{id}/subtitles/upload",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), UploadQuery),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 201, body = ExternalTrackCreatedDto),
        (status = 404, body = Problem),
        (status = 422, body = Problem)
    )
)]
pub async fn upload_subtitle(
    State(state): State<AppState>,
    _admin: Allowed<perm::SubtitlesUpload>,
    Path(id): Path<Uuid>,
    Query(q): Query<UploadQuery>,
    body: Bytes,
) -> AppResult<(StatusCode, Json<ExternalTrackCreatedDto>)> {
    let file = load_file(&state, id).await?;
    let extension = q
        .name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let (extension, codec) = subtitles::codec_for_format(&extension)
        .ok_or_else(|| AppError::field("name", "allowed: srt, ass, ssa, vtt"))?;
    if body.is_empty() || body.len() as u64 > subtitles::MAX_BYTES {
        return Err(AppError::field(
            "file",
            "subtitle file is empty or too large (max 5 MB)",
        ));
    }
    let track = subtitles::save(
        &state,
        &file,
        subtitles::NewSubtitle {
            source: "upload",
            provider: None,
            extension,
            codec,
            language: q.language.as_deref(),
            title: Some(q.name.as_str()),
            is_forced: q.forced,
            data: &body,
        },
    )
    .await?;
    Ok((StatusCode::CREATED, Json(created(&track))))
}

/// Removes an external track. Files owned by the server (downloaded subtitles, generated audio)
/// are deleted; files in the library stay.
#[utoipa::path(
    delete,
    path = "/admin/external-tracks/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn delete_external_track(
    State(state): State<AppState>,
    _admin: Allowed<perm::SubtitlesUpload>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let track = db_files::external_track(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    db_files::delete_external_track(state.db(), id).await?;
    subtitles::remove_owned_file(&state, &track).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct GenerateAudioRequest {
    /// Source audio track (`stream_index`).
    pub stream_index: i32,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct JobQueuedDto {
    /// `null` = the same job is already waiting in the queue.
    pub job_id: Option<Uuid>,
}

/// Queues generation of a compatible audio track (EAC3 5.1) from the given track. Progress is
/// in the job queue; the engine uses the finished sidecar instead of transcoding.
#[utoipa::path(
    post,
    path = "/admin/files/{id}/generate-audio",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = GenerateAudioRequest,
    responses(
        (status = 202, body = JobQueuedDto),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "Sidecar already exists"),
        (status = 422, body = Problem)
    )
)]
pub async fn generate_audio(
    State(state): State<AppState>,
    _admin: Allowed<perm::AudioGenerate>,
    Path(id): Path<Uuid>,
    Json(req): Json<GenerateAudioRequest>,
) -> AppResult<(StatusCode, Json<JobQueuedDto>)> {
    load_file(&state, id).await?;
    let is_audio = db_files::streams_of_files(state.db(), &[id])
        .await?
        .iter()
        .any(|s| s.stream_index == req.stream_index && s.kind == "audio");
    if !is_audio {
        return Err(AppError::field(
            "stream_index",
            "not an audio stream of this file",
        ));
    }
    if db_files::generated_audio(state.db(), id, req.stream_index)
        .await?
        .is_some()
    {
        return Err(AppError::Conflict("compatible audio already exists".into()));
    }
    let job_id = sidecar::enqueue(&state, id, req.stream_index).await?;
    Ok((StatusCode::ACCEPTED, Json(JobQueuedDto { job_id })))
}
