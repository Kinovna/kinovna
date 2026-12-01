//! Liveness and readiness (spec 5.20).

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use kinovna_media::tools::{self, ToolKind};
use serde::Serialize;
use utoipa::ToSchema;

use crate::state::AppState;

pub const TAG: &str = "system";

#[derive(Debug, Serialize, ToSchema)]
pub struct Health {
    pub status: &'static str,
    pub version: &'static str,
}

/// Result of a single readiness check.
#[derive(Debug, Serialize, ToSchema)]
pub struct Check {
    pub ok: bool,
    /// Component version, if available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl<E: std::fmt::Display> From<Result<String, E>> for Check {
    fn from(result: Result<String, E>) -> Self {
        match result {
            Ok(version) => Self {
                ok: true,
                version: Some(version),
                error: None,
            },
            Err(err) => Self {
                ok: false,
                version: None,
                error: Some(err.to_string()),
            },
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Readiness {
    /// `ok`, or `unavailable` if any check failed.
    pub status: &'static str,
    pub database: Check,
    pub ffmpeg: Check,
    pub ffprobe: Check,
}

/// Liveness: the process is running and responding.
#[utoipa::path(get, path = "/health", tag = TAG, responses((status = 200, body = Health)))]
pub async fn health() -> Json<Health> {
    Json(Health {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
    })
}

/// Readiness: database, ffmpeg and ffprobe available.
#[utoipa::path(
    get,
    path = "/ready",
    tag = TAG,
    responses(
        (status = 200, body = Readiness, description = "Server is ready"),
        (status = 503, body = Readiness, description = "A dependency is unavailable"),
    )
)]
pub async fn ready(State(state): State<AppState>) -> Response {
    let tools = state.tools();
    let (database, ffmpeg, ffprobe) = tokio::join!(
        kinovna_db::ping(state.db()),
        tools::version(ToolKind::Ffmpeg, &tools.ffmpeg),
        tools::version(ToolKind::Ffprobe, &tools.ffprobe),
    );
    let mut readiness = Readiness {
        status: "ok",
        database: database.into(),
        ffmpeg: ffmpeg.into(),
        ffprobe: ffprobe.into(),
    };
    if readiness.database.ok && readiness.ffmpeg.ok && readiness.ffprobe.ok {
        (StatusCode::OK, Json(readiness)).into_response()
    } else {
        readiness.status = "unavailable";
        tracing::warn!(?readiness, "readiness check failed");
        (StatusCode::SERVICE_UNAVAILABLE, Json(readiness)).into_response()
    }
}
