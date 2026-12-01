//! Notifications of the signed-in user (the bell in the header). New ones arrive live over SSE
//! (`notification_created`), the client then reloads the list.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::notifications as db;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::state::AppState;

pub const TAG: &str = "notifications";

#[derive(Debug, Serialize, ToSchema)]
pub struct NotificationDto {
    pub id: Uuid,
    /// `core`, or `plugin:<id>`.
    pub source: String,
    pub title: String,
    pub body: Option<String>,
    /// Path in Kinovna the notification leads to.
    pub link: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    pub read: bool,
}

impl From<db::NotificationRow> for NotificationDto {
    fn from(r: db::NotificationRow) -> Self {
        Self {
            id: r.id,
            source: r.source,
            title: r.title,
            body: r.body,
            link: r.link,
            created_at: r.created_at,
            read: r.read_at.is_some(),
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct NotificationList {
    /// Newest first.
    pub items: Vec<NotificationDto>,
    /// Total unread (also outside `items`).
    pub unread: i64,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// How many of the newest (1–200, default 50).
    pub limit: Option<u32>,
}

/// Notifications of the signed-in user and the unread count.
#[utoipa::path(
    get,
    path = "/me/notifications",
    tag = TAG,
    operation_id = "list_notifications",
    security(("bearer" = [])),
    params(ListQuery),
    responses((status = 200, body = NotificationList), (status = 401, body = Problem))
)]
pub async fn list(
    State(state): State<AppState>,
    auth: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<NotificationList>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let items = db::list(state.db(), auth.user_id, limit).await?;
    Ok(Json(NotificationList {
        items: items.into_iter().map(Into::into).collect(),
        unread: db::unread(state.db(), auth.user_id).await?,
    }))
}

/// Marks all notifications as read.
#[utoipa::path(
    post,
    path = "/me/notifications/read",
    tag = TAG,
    operation_id = "read_all_notifications",
    security(("bearer" = [])),
    responses((status = 204), (status = 401, body = Problem))
)]
pub async fn read_all(State(state): State<AppState>, auth: AuthUser) -> AppResult<StatusCode> {
    db::mark_read(state.db(), auth.user_id, None, OffsetDateTime::now_utc()).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Marks a notification as read.
#[utoipa::path(
    post,
    path = "/me/notifications/{id}/read",
    tag = TAG,
    operation_id = "read_notification",
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 401, body = Problem), (status = 404, body = Problem))
)]
pub async fn read(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if db::mark_read(
        state.db(),
        auth.user_id,
        Some(id),
        OffsetDateTime::now_utc(),
    )
    .await?
        == 0
        && !exists(&state, auth.user_id, id).await?
    {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn exists(state: &AppState, user_id: Uuid, id: Uuid) -> AppResult<bool> {
    Ok(
        db::list(state.db(), user_id, crate::services::notifications::KEEP)
            .await?
            .iter()
            .any(|n| n.id == id),
    )
}

/// Deletes all notifications.
#[utoipa::path(
    delete,
    path = "/me/notifications",
    tag = TAG,
    operation_id = "delete_all_notifications",
    security(("bearer" = [])),
    responses((status = 204), (status = 401, body = Problem))
)]
pub async fn delete_all(State(state): State<AppState>, auth: AuthUser) -> AppResult<StatusCode> {
    db::delete(state.db(), auth.user_id, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes a notification.
#[utoipa::path(
    delete,
    path = "/me/notifications/{id}",
    tag = TAG,
    operation_id = "delete_notification",
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 401, body = Problem), (status = 404, body = Problem))
)]
pub async fn delete(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if db::delete(state.db(), auth.user_id, Some(id)).await? == 0 {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
