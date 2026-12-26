//! User and device management (admin).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use kinovna_db::{devices, users};
use kinovna_domain::auth::{hash_password, validate_password, validate_username};
use kinovna_domain::permissions::{ADMIN_ROLE, USER_ROLE};
use kinovna_extensions::events::EventPayload;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::dto::{DeviceDto, DeviceInfo, TokenResponse, UserDto};
use crate::error::{AppError, AppResult, Problem};
use crate::services::roles;
use crate::services::sessions::{Origin, create_device, issue_tokens};
use crate::state::AppState;

pub const TAG: &str = "admin-users";

pub async fn hash_new_password(password: String) -> AppResult<String> {
    validate_password(&password).map_err(|m| AppError::field("password", m))?;
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::internal)
}

pub fn check_username(username: &str) -> AppResult<()> {
    validate_username(username).map_err(|m| AppError::field("username", m))
}

/// List of users.
#[utoipa::path(get, path = "/admin/users", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<UserDto>), (status = 403, body = Problem)))]
pub async fn list_users(
    State(state): State<AppState>,
    _admin: Allowed<perm::Users>,
) -> AppResult<Json<Vec<UserDto>>> {
    Ok(Json(
        // account profiles are managed in the account, not here
        users::list_accounts(state.db())
            .await?
            .into_iter()
            .map(UserDto::from)
            .collect(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateUser {
    pub username: String,
    pub password: String,
    /// Role key (`user`, `admin` or custom).
    #[schema(example = "user")]
    pub role: String,
}

async fn check_role(state: &AppState, role: &str) -> AppResult<()> {
    if roles::exists(state, role).await? {
        Ok(())
    } else {
        Err(AppError::field("role", "role does not exist"))
    }
}

/// Creates a user.
#[utoipa::path(
    post,
    path = "/admin/users",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateUser,
    responses((status = 201, body = UserDto), (status = 409, body = Problem), (status = 422, body = Problem))
)]
pub async fn create_user(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Users>,
    Json(req): Json<CreateUser>,
) -> AppResult<(StatusCode, Json<UserDto>)> {
    let username = req.username.trim().to_owned();
    check_username(&username)?;
    check_role(&state, &req.role).await?;
    let hash = hash_new_password(req.password).await?;
    let id = Uuid::now_v7();
    match users::insert(
        state.db(),
        id,
        &username,
        &hash,
        &req.role,
        OffsetDateTime::now_utc(),
    )
    .await
    {
        Ok(()) => {}
        Err(err) if kinovna_db::is_unique_violation(&err) => {
            return Err(AppError::Conflict(
                "a user with this name already exists".into(),
            ));
        }
        Err(err) => return Err(err.into()),
    }
    state.events().publish(
        Some(admin.user_id),
        EventPayload::UserCreated {
            created_user_id: id,
        },
    );
    let user = users::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok((StatusCode::CREATED, Json(user.into())))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateUser {
    pub password: Option<String>,
    /// Role key.
    #[schema(example = "admin")]
    pub role: Option<String>,
    pub disabled: Option<bool>,
    /// Access until (subscription), also applies to account profiles; `null` = no limit, unchanged
    /// when omitted.
    #[serde(default, deserialize_with = "crate::dto::present_datetime")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub access_until: Option<Option<OffsetDateTime>>,
    /// Library pages per minute, also for the account's profiles; `null` = the general limit, 0 = no
    /// request limits, unchanged when omitted.
    #[serde(default, deserialize_with = "crate::dto::present")]
    #[schema(value_type = Option<u16>)]
    pub list_rate_limit: Option<Option<u16>>,
    /// Videos playing at once on the account with all its profiles; `null` = the general limit, 0 =
    /// unlimited, unchanged when omitted.
    #[serde(default, deserialize_with = "crate::dto::present")]
    #[schema(value_type = Option<u16>)]
    pub max_streams: Option<Option<u16>>,
}

/// User edit. Changing the password or blocking signs them out of all devices; enabling a
/// registration waiting for approval approves it.
/// The last active administrator must not lose the role or be blocked.
#[utoipa::path(
    patch,
    path = "/admin/users/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateUser,
    responses((status = 200, body = UserDto), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn update_user(
    State(state): State<AppState>,
    _admin: Allowed<perm::Users>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateUser>,
) -> AppResult<Json<UserDto>> {
    if let Some(role) = &req.role {
        check_role(&state, role).await?;
    }
    let hash = match req.password {
        Some(p) => Some(hash_new_password(p).await?),
        None => None,
    };
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let user = users::get(&mut *tx, id).await?.ok_or(AppError::NotFound)?;
    let loses_admin = user.role == ADMIN_ROLE
        && !user.disabled
        && (req.role.as_deref().is_some_and(|r| r != ADMIN_ROLE) || req.disabled == Some(true));
    if loses_admin && users::count_active_admins(&mut *tx).await? <= 1 {
        return Err(AppError::Conflict(
            "the last active administrator must remain".into(),
        ));
    }
    if let Some(role) = &req.role {
        users::set_role(&mut *tx, id, role).await?;
    }
    if let Some(disabled) = req.disabled {
        users::set_disabled(&mut *tx, id, disabled).await?;
        if !disabled && user.approval_pending {
            // enabling a waiting registration approves it
            users::clear_approval(&mut *tx, id).await?;
        }
    }
    if let Some(hash) = &hash {
        users::set_password(&mut *tx, id, hash).await?;
    }
    if let Some(until) = req.access_until {
        users::set_access_until(&mut *tx, id, until).await?;
    }
    if let Some(limit) = req.list_rate_limit {
        users::set_list_rate_limit(&mut *tx, id, limit).await?;
    }
    if let Some(max) = req.max_streams {
        users::set_max_streams(&mut *tx, id, max).await?;
    }
    if hash.is_some() || req.disabled == Some(true) {
        devices::revoke_user_tokens(&mut *tx, id, now).await?;
    }
    // account profiles: the account's role (a regular role for a manager) and blocking follow it
    let profiles = users::profile_ids(&mut *tx, id).await?;
    for &profile in &profiles {
        if let Some(role) = &req.role {
            let role = if role == ADMIN_ROLE { USER_ROLE } else { role };
            users::set_role(&mut *tx, profile, role).await?;
        }
        if let Some(disabled) = req.disabled {
            users::set_disabled(&mut *tx, profile, disabled).await?;
            if disabled {
                devices::revoke_user_tokens(&mut *tx, profile, now).await?;
            }
        }
    }
    let user = users::get(&mut *tx, id).await?.ok_or(AppError::NotFound)?;
    tx.commit().await?;
    state.roles().invalidate_user(id);
    for profile in profiles {
        state.roles().invalidate_user(profile);
    }
    Ok(Json(user.into()))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ImpersonateRequest {
    /// The manager's device; a device "manager → name" is created for the user and is
    /// signed out on return.
    pub device: DeviceInfo,
}

/// Signing in as another user (without their password). Issues tokens for a new device of the user
/// named after the manager; as another manager, as a blocked user or as oneself it is not possible.
#[utoipa::path(
    post,
    path = "/admin/users/{id}/impersonate",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = ImpersonateRequest,
    responses(
        (status = 200, body = TokenResponse),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "yourself, an administrator or a disabled user"),
        (status = 422, body = Problem),
    )
)]
pub async fn impersonate(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Users>,
    Path(id): Path<Uuid>,
    Json(req): Json<ImpersonateRequest>,
) -> AppResult<Json<TokenResponse>> {
    req.device.validate("device")?;
    if id == admin.user_id {
        return Err(AppError::Conflict(
            "you are already signed in as yourself".into(),
        ));
    }
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let user = users::get(&mut *tx, id).await?.ok_or(AppError::NotFound)?;
    if user.role == ADMIN_ROLE {
        return Err(AppError::Conflict(
            "you cannot sign in as another administrator".into(),
        ));
    }
    if user.disabled {
        return Err(AppError::Conflict("the user is disabled".into()));
    }
    let admin_name = users::get(&mut *tx, admin.user_id)
        .await?
        .map_or_else(|| "admin".to_owned(), |u| u.username);
    let name: String = format!("{admin_name} → {}", req.device.name.trim())
        .chars()
        .take(128)
        .collect();
    let device = DeviceInfo { name, ..req.device };
    let device_id = create_device(&mut tx, user.id, &device, Origin::Impersonation, now).await?;
    let tokens = issue_tokens(&state, &mut tx, user, device_id, now).await?;
    tx.commit().await?;
    tracing::info!(admin_id = %admin.user_id, user_id = %id, %device_id, "impersonation");
    Ok(Json(tokens))
}

/// Deletes a user including their devices and watch state.
#[utoipa::path(
    delete,
    path = "/admin/users/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn delete_user(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Users>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if id == admin.user_id {
        return Err(AppError::Conflict("you cannot delete yourself".into()));
    }
    let mut tx = state.db().begin().await?;
    let user = users::get(&mut *tx, id).await?.ok_or(AppError::NotFound)?;
    if user.role == ADMIN_ROLE && !user.disabled && users::count_active_admins(&mut *tx).await? <= 1
    {
        return Err(AppError::Conflict(
            "the last active administrator must remain".into(),
        ));
    }
    users::delete(&mut *tx, id).await?;
    tx.commit().await?;
    state.roles().invalidate_user(id);
    Ok(StatusCode::NO_CONTENT)
}

/// All devices of all users.
#[utoipa::path(get, path = "/admin/devices", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<DeviceDto>)))]
pub async fn list_devices(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Devices>,
) -> AppResult<Json<Vec<DeviceDto>>> {
    let users = users::list(state.db()).await?;
    let names: HashMap<Uuid, String> = crate::dto::user_labels(&users);
    let accounts: HashMap<Uuid, Uuid> = users
        .iter()
        .map(|u| (u.id, u.owner_id.unwrap_or(u.id)))
        .collect();
    let list = devices::list(state.db(), None).await?;
    Ok(Json(
        list.into_iter()
            .map(|d| {
                let username = names.get(&d.user_id).cloned();
                let account_id = accounts.get(&d.user_id).copied();
                DeviceDto {
                    account_id,
                    ..DeviceDto::new(d, Some(admin.device_id), username)
                }
            })
            .collect(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SignOutDevices {
    /// Account (main user): signs out its devices and the devices of its profiles;
    /// `null` = devices of all users.
    pub account_id: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SignedOut {
    /// How many devices were signed out.
    pub count: u64,
}

/// Bulk device sign-out for an account or all users (except the device the
/// request came from).
#[utoipa::path(
    post,
    path = "/admin/devices/sign-out",
    operation_id = "sign_out_devices",
    tag = TAG,
    security(("bearer" = [])),
    request_body = SignOutDevices,
    responses((status = 200, body = SignedOut), (status = 404, body = Problem))
)]
pub async fn sign_out_devices(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Devices>,
    Json(req): Json<SignOutDevices>,
) -> AppResult<Json<SignedOut>> {
    let count = match req.account_id {
        Some(account) => {
            let owner = users::get(state.db(), account)
                .await?
                .filter(|u| u.owner_id.is_none())
                .ok_or(AppError::NotFound)?;
            let mut ids = users::profile_ids(state.db(), owner.id).await?;
            ids.push(owner.id);
            devices::delete_all(state.db(), Some(&ids), Some(admin.device_id)).await?
        }
        None => devices::delete_all(state.db(), None, Some(admin.device_id)).await?,
    };
    tracing::info!(admin_id = %admin.user_id, account = ?req.account_id, count, "devices signed out");
    Ok(Json(SignedOut { count }))
}

/// Removes a device (signs it out).
#[utoipa::path(
    delete,
    path = "/admin/devices/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn delete_device(
    State(state): State<AppState>,
    _admin: Allowed<perm::Devices>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if !devices::delete(state.db(), id).await? {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
