//! HLS delivery (server spec 5.12): master and media playlist, segments, seek and termination.
//! All files of a session share the signature of the prefix `/api/v1/hls/{id}`; the server appends it
//! to every URI in the playlist because players do not carry over the parent's query.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_media::hls;
use serde::{Deserialize, Serialize};
use tokio_util::io::ReaderStream;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::routes::playback::{SignedQuery, TAG, authorize};
use crate::services::hls::Session;
use crate::services::playback as svc;
use crate::state::AppState;

const PLAYLIST_TYPE: &str = "application/vnd.apple.mpegurl";

/// Session the caller may use (owner by signature or token).
async fn owned_session(
    state: &AppState,
    id: Uuid,
    q: SignedQuery,
    user: Option<AuthUser>,
) -> AppResult<(std::sync::Arc<Session>, String)> {
    let query = match (&q.uid, &q.exp, &q.sig) {
        (Some(uid), Some(exp), Some(sig)) => format!("uid={uid}&exp={exp}&sig={sig}"),
        _ => String::new(),
    };
    let user_id = authorize(state, &svc::hls_path(id), q, user).await?;
    let session = state
        .hls()
        .get(id)
        .filter(|s| s.user_id == user_id)
        .ok_or(AppError::NotFound)?;
    Ok((session, query))
}

fn no_cache(mut res: Response) -> Response {
    res.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-store"),
    );
    res
}

fn playlist_response(text: String) -> Response {
    no_cache(([(header::CONTENT_TYPE, PLAYLIST_TYPE)], text).into_response())
}

/// Playlisty (`master.m3u8`, `index.m3u8`), `init.mp4` a segmenty `seg_NNNNN.m4s`.
/// ffmpeg is started on the first request for `index.m3u8`.
#[utoipa::path(
    get,
    path = "/hls/{id}/{file}",
    tag = TAG,
    params(("id" = Uuid, Path), ("file" = String, Path), SignedQuery),
    responses(
        (status = 200, description = "Playlist or media segment"),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 503, body = Problem, description = "Conversion failed or did not start in time")
    )
)]
pub async fn file(
    State(state): State<AppState>,
    Path((id, name)): Path<(Uuid, String)>,
    Query(q): Query<SignedQuery>,
    user: Option<AuthUser>,
) -> AppResult<Response> {
    let (session, query) = owned_session(&state, id, q, user).await?;
    let ffmpeg = state.tools().ffmpeg;
    match name.as_str() {
        hls::MASTER => {
            let index = if query.is_empty() {
                hls::INDEX.to_owned()
            } else {
                format!("{}?{query}", hls::INDEX)
            };
            Ok(playlist_response(hls::master_playlist(
                session.info(),
                &index,
            )))
        }
        hls::INDEX => {
            let text = session.playlist(&ffmpeg).await?;
            Ok(playlist_response(if query.is_empty() {
                text
            } else {
                hls::sign_playlist(&text, &query)
            }))
        }
        _ => {
            let path = session.media_file(&name).await?;
            let file = tokio::fs::File::open(&path)
                .await
                .map_err(|_| AppError::NotFound)?;
            let len = file.metadata().await.map(|m| m.len()).ok();
            let content_type = if name == hls::INIT {
                "video/mp4"
            } else {
                "video/iso.segment"
            };
            let mut res = Body::from_stream(ReaderStream::new(file)).into_response();
            let h = res.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
            if let Some(len) = len {
                h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
            }
            h.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=3600"),
            );
            Ok(res)
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SeekRequest {
    /// Absolute position in the media.
    pub position_ms: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SeekResponse {
    /// New start of the stream (`stream_offset_ms`). The client reloads the playlist from the beginning.
    pub stream_offset_ms: i64,
}

/// Seek outside the generated range: ffmpeg is restarted from the new position. Video is copied,
/// so the picture starts at the nearest preceding keyframe.
#[utoipa::path(
    post,
    path = "/hls/{id}/seek",
    tag = TAG,
    params(("id" = Uuid, Path), SignedQuery),
    request_body = SeekRequest,
    responses((status = 200, body = SeekResponse), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn seek(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<SignedQuery>,
    user: Option<AuthUser>,
    Json(req): Json<SeekRequest>,
) -> AppResult<Json<SeekResponse>> {
    if req.position_ms < 0 {
        return Err(AppError::field(
            "position_ms",
            "position must not be negative",
        ));
    }
    let (session, _) = owned_session(&state, id, q, user).await?;
    session
        .restart(req.position_ms, &state.tools().ffmpeg)
        .await?;
    Ok(Json(SeekResponse {
        stream_offset_ms: session.start_ms().await,
    }))
}

/// Ends the session (ffmpeg is stopped, files are deleted).
#[utoipa::path(
    delete,
    path = "/hls/{id}",
    tag = TAG,
    params(("id" = Uuid, Path), SignedQuery),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn end(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<SignedQuery>,
    user: Option<AuthUser>,
) -> AppResult<StatusCode> {
    owned_session(&state, id, q, user).await?;
    state.hls().remove(id).await;
    Ok(StatusCode::NO_CONTENT)
}
