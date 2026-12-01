//! Scheduled tasks (as in Jellyfin): overview with last and next run, manual start,
//! schedule change and run history.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use kinovna_db::tasks::{self as db_tasks, TaskRunRow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::services::settings::Changes;
use crate::services::tasks::{self, LiveRun, TaskInfo};
use crate::state::AppState;

pub const TAG: &str = "admin-tasks";

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskRunDto {
    /// `schedule` or `manual`
    pub trigger: String,
    /// `running`, `completed`, `failed`
    pub status: String,
    /// English description of the result or error.
    pub message: Option<String>,
    /// Counts for the translated text (`key` optionally selects a different text than by task).
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub result: Option<Value>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub started_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub finished_at: Option<OffsetDateTime>,
}

impl From<TaskRunRow> for TaskRunDto {
    fn from(r: TaskRunRow) -> Self {
        Self {
            trigger: r.trigger_kind,
            status: r.status,
            message: r.message,
            result: r.result.map(|r| r.0),
            started_at: r.started_at,
            finished_at: r.finished_at,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TaskDto {
    /// `scan_libraries`, `refresh_metadata`, `check_media`, `cleanup` (name and description translated by the UI),
    /// or `plugin.<id>.<task>` from an extension
    pub id: String,
    /// `library`, `maintenance`, `plugins`
    pub category: String,
    /// Name and description from the extension (built-in tasks do not have them, the UI translates them).
    pub name: Option<String>,
    pub description: Option<String>,
    /// Cron expression (s m h day month day_of_week), empty = manual only.
    pub schedule: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub next_run: Option<OffsetDateTime>,
    /// Running task with progress.
    pub running: Option<LiveRun>,
    pub last_run: Option<TaskRunDto>,
}

/// `running` is read before the history from the DB: a task that finishes in the meantime already has a result in the DB.
fn task_dto(
    state: &AppState,
    task: &TaskInfo,
    running: Option<LiveRun>,
    last: Option<TaskRunRow>,
) -> TaskDto {
    let schedule = state.settings().snapshot().str(&task.schedule_key);
    TaskDto {
        id: task.id.clone(),
        category: task.category.clone(),
        name: task.name.clone(),
        description: task.description.clone(),
        next_run: tasks::next_run(&schedule),
        schedule,
        running,
        last_run: last.map(TaskRunDto::from),
    }
}

async fn one(state: &AppState, task: &TaskInfo) -> AppResult<TaskDto> {
    let running = state.tasks().running(&task.id);
    let last = db_tasks::history(state.db(), &task.id, 1)
        .await?
        .into_iter()
        .next();
    Ok(task_dto(state, task, running, last))
}

fn def(state: &AppState, id: &str) -> AppResult<TaskInfo> {
    tasks::find(state, id).ok_or(AppError::NotFound)
}

/// All scheduled tasks.
#[utoipa::path(
    get,
    path = "/admin/tasks",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<TaskDto>))
)]
pub async fn list_tasks(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksView>,
) -> AppResult<Json<Vec<TaskDto>>> {
    let all = tasks::all(&state);
    let running: Vec<Option<LiveRun>> = all.iter().map(|t| state.tasks().running(&t.id)).collect();
    let mut last: HashMap<String, TaskRunRow> = db_tasks::latest(state.db())
        .await?
        .into_iter()
        .map(|r| (r.task_id.clone(), r))
        .collect();
    Ok(Json(
        all.iter()
            .zip(running)
            .map(|(t, running)| task_dto(&state, t, running, last.remove(&t.id)))
            .collect(),
    ))
}

/// One task (progress of a running task, last run).
#[utoipa::path(
    get,
    path = "/admin/tasks/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = TaskDto), (status = 404, body = Problem))
)]
pub async fn get_task(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksView>,
    Path(id): Path<String>,
) -> AppResult<Json<TaskDto>> {
    let task = def(&state, &id)?;
    Ok(Json(one(&state, &task).await?))
}

/// Manual task start.
#[utoipa::path(
    post,
    path = "/admin/tasks/{id}/run",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 202, body = TaskDto), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn run_task(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksRun>,
    Path(id): Path<String>,
) -> AppResult<(StatusCode, Json<TaskDto>)> {
    let task = def(&state, &id)?;
    tasks::start(&state, &task.id, "manual")?;
    Ok((StatusCode::ACCEPTED, Json(one(&state, &task).await?)))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetSchedule {
    /// Cron expression (6 fields: s m h day month day_of_week), empty = manual only.
    pub schedule: String,
}

/// Schedule change (applies immediately, without a restart).
#[utoipa::path(
    put,
    path = "/admin/tasks/{id}/schedule",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    request_body = SetSchedule,
    responses((status = 200, body = TaskDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_schedule(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::TasksSchedule>,
    Path(id): Path<String>,
    Json(req): Json<SetSchedule>,
) -> AppResult<Json<TaskDto>> {
    let task = def(&state, &id)?;
    let changes: Changes = [(
        task.schedule_key.clone(),
        Some(Value::String(req.schedule.trim().to_owned())),
    )]
    .into();
    state
        .settings()
        .update(
            state.db(),
            state.secrets().current().keyring(),
            &changes,
            Some(admin.user_id),
        )
        .await?;
    Ok(Json(one(&state, &task).await?))
}

/// Last 20 runs of the task.
#[utoipa::path(
    get,
    path = "/admin/tasks/{id}/history",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = Vec<TaskRunDto>), (status = 404, body = Problem))
)]
pub async fn task_history(
    State(state): State<AppState>,
    _admin: Allowed<perm::TasksView>,
    Path(id): Path<String>,
) -> AppResult<Json<Vec<TaskRunDto>>> {
    let task = def(&state, &id)?;
    let rows = db_tasks::history(state.db(), &task.id, 20).await?;
    Ok(Json(rows.into_iter().map(TaskRunDto::from).collect()))
}
