//! Admin job queue (server spec 5.18): list, retry, cancel.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::jobs::{self, JobRow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::state::AppState;

pub const TAG: &str = "admin-jobs";

#[derive(Debug, Serialize, ToSchema)]
pub struct JobDto {
    pub id: Uuid,
    pub kind: String,
    #[schema(value_type = std::collections::HashMap<String, serde_json::Value>)]
    pub payload: Value,
    /// `queued`, `running`, `done`, `failed`, `cancelled`
    pub status: String,
    pub attempts: i32,
    pub max_attempts: i32,
    pub progress: Option<f64>,
    pub error: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub run_after: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
}

impl From<JobRow> for JobDto {
    fn from(j: JobRow) -> Self {
        Self {
            id: j.id,
            kind: j.kind,
            payload: j.payload.0,
            status: j.status,
            attempts: j.attempts,
            max_attempts: j.max_attempts,
            progress: j.progress,
            error: j.error,
            run_after: j.run_after,
            created_at: j.created_at,
            updated_at: j.updated_at,
        }
    }
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct JobsQuery {
    pub status: Option<String>,
}

/// Last 200 jobs.
#[utoipa::path(
    get,
    path = "/admin/jobs",
    tag = TAG,
    security(("bearer" = [])),
    params(JobsQuery),
    responses((status = 200, body = Vec<JobDto>))
)]
pub async fn list_jobs(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksView>,
    Query(q): Query<JobsQuery>,
) -> AppResult<Json<Vec<JobDto>>> {
    let rows = jobs::list(state.db(), q.status.as_deref(), 200).await?;
    Ok(Json(rows.into_iter().map(JobDto::from).collect()))
}

async fn transition(state: &AppState, id: Uuid, from: &[&str], to: &str) -> AppResult<StatusCode> {
    jobs::get(state.db(), id).await?.ok_or(AppError::NotFound)?;
    if jobs::set_status(state.db(), id, from, to, OffsetDateTime::now_utc()).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::Conflict(format!("job cannot change to {to} now")))
    }
}

/// New attempt for a failed or canceled job.
#[utoipa::path(
    post,
    path = "/admin/jobs/{id}/retry",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn retry_job(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksRun>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    transition(&state, id, &["failed", "cancelled"], "queued").await
}

/// Cancels a waiting job.
#[utoipa::path(
    post,
    path = "/admin/jobs/{id}/cancel",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn cancel_job(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksRun>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    transition(&state, id, &["queued"], "cancelled").await
}
