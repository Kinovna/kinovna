//! Internal source endpoint for ffprobe, MediaInfo and ffmpeg (server spec 5.24).
//! Listens on loopback only (`KINOVNA_INTERNAL_BIND`), returns 403 without a valid signature.
//! Not part of the public API or OpenAPI.

use axum::Router;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use kinovna_domain::signing::Signature;
use serde::Deserialize;
use uuid::Uuid;

use crate::http_range::{FileMeta, serve};
use crate::services::internal;
use crate::state::AppState;

#[derive(Deserialize)]
struct SignedQuery {
    uid: Uuid,
    exp: i64,
    sig: String,
}

async fn source(
    State(state): State<AppState>,
    method: Method,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    query: Result<Query<SignedQuery>, QueryRejection>,
) -> Response {
    let Ok(Query(q)) = query else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let signature = Signature {
        uid: q.uid,
        exp: q.exp,
        sig: q.sig,
    };
    if internal::verify(state.secrets().current().hmac_key(), id, &signature).is_err() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(src) = state.internal().get(id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let size = match src.plain_size().await {
        Ok(size) => size,
        Err(err) => {
            tracing::warn!(error = %err, "internal source unavailable");
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };
    let etag = format!("\"{id}-{size}\"");
    let meta = FileMeta {
        size,
        content_type: "application/octet-stream",
        etag: Some(&etag),
    };
    serve(&method, &headers, meta, |span| async move {
        src.open(span).await
    })
    .await
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/internal/source/{id}", get(source).head(source))
        .with_state(state)
}
