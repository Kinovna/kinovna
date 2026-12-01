//! Roles and permissions: the administrator decides what each role may do (core and plugins).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serde::Deserialize;
use utoipa::ToSchema;

use crate::auth::{Allowed, perm};
use crate::error::{AppResult, Problem};
use crate::services::roles::{self as svc, ContentInput, PermissionDto, RoleDto};
use crate::state::AppState;

pub const TAG: &str = "roles";

/// All permissions that can be given to roles: core and permissions of installed plugins.
#[utoipa::path(
    get,
    path = "/admin/permissions",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<PermissionDto>))
)]
pub async fn permissions(
    State(state): State<AppState>,
    _admin: Allowed<perm::UsersOrRoles>,
) -> Json<Vec<PermissionDto>> {
    Json(svc::catalog(&state))
}

/// Roles with user counts.
#[utoipa::path(
    get,
    path = "/admin/roles",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<RoleDto>))
)]
pub async fn list_roles(
    State(state): State<AppState>,
    _admin: Allowed<perm::UsersOrRoles>,
) -> AppResult<Json<Vec<RoleDto>>> {
    Ok(Json(svc::list(&state).await?))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateRole {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Permission patterns (`library.add`, `plugin.*.use`, `plugin.trakt.*`…).
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Content restrictions.
    #[serde(flatten)]
    pub content: ContentInput,
}

/// New role (the key is derived from the name).
#[utoipa::path(
    post,
    path = "/admin/roles",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateRole,
    responses((status = 201, body = RoleDto), (status = 422, body = Problem))
)]
pub async fn create_role(
    State(state): State<AppState>,
    _admin: Allowed<perm::Roles>,
    Json(req): Json<CreateRole>,
) -> AppResult<(StatusCode, Json<RoleDto>)> {
    let role = svc::create(
        &state,
        &req.name,
        &req.description,
        &req.permissions,
        &req.content,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(role)))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateRole {
    pub name: Option<String>,
    pub description: Option<String>,
    pub permissions: Option<Vec<String>>,
    /// New content restrictions (whole; unchanged when omitted).
    pub content: Option<ContentInput>,
}

/// Role edit (the administrator role cannot be changed). A change applies to users right away.
#[utoipa::path(
    patch,
    path = "/admin/roles/{key}",
    tag = TAG,
    security(("bearer" = [])),
    params(("key" = String, Path)),
    request_body = UpdateRole,
    responses((status = 200, body = RoleDto), (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
pub async fn update_role(
    State(state): State<AppState>,
    _admin: Allowed<perm::Roles>,
    Path(key): Path<String>,
    Json(req): Json<UpdateRole>,
) -> AppResult<Json<RoleDto>> {
    Ok(Json(
        svc::update(
            &state,
            &key,
            req.name.as_deref(),
            req.description.as_deref(),
            req.permissions.as_deref(),
            req.content.as_ref(),
        )
        .await?,
    ))
}

/// Deletes a custom role (no user may have it).
#[utoipa::path(
    delete,
    path = "/admin/roles/{key}",
    tag = TAG,
    security(("bearer" = [])),
    params(("key" = String, Path)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn delete_role(
    State(state): State<AppState>,
    _admin: Allowed<perm::Roles>,
    Path(key): Path<String>,
) -> AppResult<StatusCode> {
    svc::delete(&state, &key).await?;
    Ok(StatusCode::NO_CONTENT)
}
