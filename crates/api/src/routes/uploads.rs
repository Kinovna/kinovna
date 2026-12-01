//! Data of uploaded files (an upload is opened by a plugin via `host.files.upload`, see
//! `services::uploads`). Parts are sent by the browser of the user who opened the upload.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppResult, Problem};
use crate::services::uploads::{CHUNK_BYTES, Status, Upload};
use crate::state::AppState;

pub const TAG: &str = "uploads";

#[derive(Debug, Serialize, ToSchema)]
pub struct UploadStatusDto {
    /// How many bytes the server has (the next part continues from here).
    pub received: u64,
    pub size: u64,
    /// The file is complete and in place.
    pub done: bool,
    /// Relative path in the root.
    pub path: String,
    /// Recommended size of one part.
    pub chunk_size: u64,
}

fn dto(upload: &Upload, status: Status) -> UploadStatusDto {
    UploadStatusDto {
        received: status.received,
        size: upload.size,
        done: status.done,
        path: upload.rel_path.clone(),
        chunk_size: CHUNK_BYTES,
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ChunkQuery {
    /// Byte the part starts at (must match `received`).
    pub offset: u64,
}

/// Upload state (where to continue after an outage).
#[utoipa::path(
    get,
    path = "/uploads/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = UploadStatusDto), (status = 404, body = Problem))
)]
pub async fn upload_status(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<UploadStatusDto>> {
    let upload = state.uploads().get(id, auth.user_id)?;
    let status = state.uploads().status(&upload).await;
    Ok(Json(dto(&upload, status)))
}

/// Part of a file from `offset` (body = data). The last part completes the file.
#[utoipa::path(
    put,
    path = "/uploads/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), ChunkQuery),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 200, body = UploadStatusDto),
        (status = 400, body = Problem),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "offset mismatch or the target appeared meanwhile"),
        (status = 410, body = Problem)
    )
)]
pub async fn upload_chunk(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Query(q): Query<ChunkQuery>,
    body: Body,
) -> AppResult<Json<UploadStatusDto>> {
    let upload = state.uploads().get(id, auth.user_id)?;
    let status = state.uploads().write(&upload, q.offset, body).await?;
    Ok(Json(dto(&upload, status)))
}

/// Cancels the upload (the temporary file is deleted).
#[utoipa::path(
    delete,
    path = "/uploads/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn cancel_upload(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let upload = state.uploads().get(id, auth.user_id)?;
    state.uploads().cancel(&upload).await;
    Ok(StatusCode::NO_CONTENT)
}
