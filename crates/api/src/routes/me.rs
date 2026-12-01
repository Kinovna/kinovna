//! Current user and their devices.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use kinovna_db::{devices, users};
use kinovna_domain::auth::{hash_password, validate_password, verify_password};
use kinovna_domain::lang::is_supported;
use kinovna_domain::permissions::{keys, plugin_use};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::dto::{DeviceDto, UserDto};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::admin_settings::{SettingsGroup, UpdateSettings};
use crate::services::checks::CheckReport;
use crate::services::track_preferences::{self as track_prefs, SubtitleStyle, TrackPreferences};
use crate::services::{access, i18n, roles, user_settings};
use crate::state::AppState;

pub const TAG: &str = "me";

#[derive(Debug, Serialize, ToSchema)]
pub struct Me {
    pub user: UserDto,
    pub device_id: Uuid,
    /// Interface and metadata language in effect (the chosen one, or the server's default language).
    pub language: String,
    /// Name of the user's role.
    pub role_name: String,
    /// Specific permissions (core and plugins) the client uses to show features.
    pub permissions: Vec<String>,
    /// Access (subscription); `null` = no limit.
    pub access: Option<AccessDto>,
}

/// Access until (subscription) of the signed-in user.
#[derive(Debug, Serialize, ToSchema)]
pub struct AccessDto {
    /// Access until.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub until: OffsetDateTime,
    /// When playback ends (access until and grace period).
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub blocks_at: OffsetDateTime,
    /// Playback is blocked (access and grace period expired).
    pub expired: bool,
    /// Page where the user extends their access (`null` = the manager has not set it).
    pub renew_link: Option<String>,
}

/// Signed-in user.
#[utoipa::path(get, path = "/me", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Me), (status = 401, body = Problem)))]
pub async fn me(State(state): State<AppState>, auth: AuthUser) -> AppResult<Json<Me>> {
    let user = users::get(state.db(), auth.user_id)
        .await?
        .filter(|u| !u.disabled)
        .ok_or_else(|| AppError::unauthorized("invalid_token", "user does not exist"))?;
    let language = i18n::user_language(&state, auth.user_id).await?;
    let role_name = roles::get(&state, &auth.role)
        .await
        .map(|r| r.name)
        .unwrap_or_else(|_| auth.role.to_string());
    let access = match (
        user.access_until,
        access::blocks_at(&state, user.access_until),
    ) {
        (Some(until), Some(blocks_at)) => Some(AccessDto {
            until,
            blocks_at,
            expired: access::expired(&state, &user),
            renew_link: access::renew_link(&state),
        }),
        _ => None,
    };
    Ok(Json(Me {
        access,
        user: user.into(),
        device_id: auth.device_id,
        language,
        role_name,
        permissions: roles::effective(&state, &auth.perms),
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetLanguage {
    /// `en`, `cs`, `sk`, or `null` for the server's default language.
    pub language: Option<String>,
}

/// Interface and metadata language of the signed-in user.
#[utoipa::path(
    put,
    path = "/me/language",
    tag = TAG,
    security(("bearer" = [])),
    request_body = SetLanguage,
    responses((status = 200, body = Me), (status = 401, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_language(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<SetLanguage>,
) -> AppResult<Json<Me>> {
    if let Some(lang) = req.language.as_deref()
        && !is_supported(lang)
    {
        return Err(AppError::field(
            "language",
            "supported languages: en, cs, sk",
        ));
    }
    users::set_language(state.db(), auth.user_id, req.language.as_deref()).await?;
    me(State(state), auth).await
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChangePassword {
    pub current_password: String,
    pub new_password: String,
}

/// Change of one's own password. Other devices are signed out.
#[utoipa::path(
    put,
    path = "/me/password",
    tag = TAG,
    security(("bearer" = [])),
    request_body = ChangePassword,
    responses((status = 204), (status = 401, body = Problem), (status = 422, body = Problem))
)]
pub async fn change_password(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ChangePassword>,
) -> AppResult<StatusCode> {
    if !auth.can(keys::PROFILE_PASSWORD) {
        return Err(AppError::Forbidden);
    }
    validate_password(&req.new_password).map_err(|m| AppError::field("new_password", m))?;
    let user = users::get(state.db(), auth.user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let hash = tokio::task::spawn_blocking(move || {
        verify_password(&req.current_password, &user.password_hash)
            .then(|| hash_password(&req.new_password))
            .transpose()
    })
    .await
    .map_err(AppError::internal)?
    .map_err(AppError::internal)?
    .ok_or_else(|| AppError::field("current_password", "current password is incorrect"))?;

    let mut tx = state.db().begin().await?;
    users::set_password(&mut *tx, auth.user_id, &hash).await?;
    devices::revoke_user_tokens_except(
        &mut *tx,
        auth.user_id,
        auth.device_id,
        OffsetDateTime::now_utc(),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Device of the signed-in user.
#[utoipa::path(get, path = "/devices", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<DeviceDto>)))]
pub async fn my_devices(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<Vec<DeviceDto>>> {
    let list = devices::list(state.db(), Some(auth.user_id)).await?;
    Ok(Json(
        list.into_iter()
            .map(|d| DeviceDto::new(d, Some(auth.device_id), None))
            .collect(),
    ))
}

/// Signs out all other own devices (only the one the request came from stays).
#[utoipa::path(
    post,
    path = "/devices/sign-out-others",
    operation_id = "sign_out_other_devices",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = crate::routes::admin_users::SignedOut))
)]
pub async fn sign_out_other_devices(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<crate::routes::admin_users::SignedOut>> {
    let count =
        devices::delete_all(state.db(), Some(&[auth.user_id]), Some(auth.device_id)).await?;
    Ok(Json(crate::routes::admin_users::SignedOut { count }))
}

/// Removes an own device (signs it out).
#[utoipa::path(
    delete,
    path = "/devices/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn delete_my_device(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let device = devices::get(state.db(), id)
        .await?
        .filter(|d| d.user_id == auth.user_id)
        .ok_or(AppError::NotFound)?;
    devices::delete(state.db(), device.id).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- linked accounts (per-user extension settings) ----------

/// Linked services from extensions (e.g. a tracking service) with the signed-in user's settings.
/// The form is rendered from the schema, secret values are not returned.
#[utoipa::path(
    get,
    path = "/me/integrations",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<SettingsGroup>))
)]
pub async fn my_integrations(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<Vec<SettingsGroup>>> {
    Ok(Json(usable(
        &auth,
        user_settings::describe(&state, auth.user_id).await?,
    )))
}

/// Plugin groups the user's role may use (`plugin.<id>.use`).
fn usable(auth: &AuthUser, groups: Vec<SettingsGroup>) -> Vec<SettingsGroup> {
    groups
        .into_iter()
        .filter(|g| can_use(auth, &g.id))
        .collect()
}

fn can_use(auth: &AuthUser, group: &str) -> bool {
    group
        .strip_prefix("plugin.")
        .is_some_and(|plugin| auth.can(&plugin_use(plugin)))
}

/// The user may use the group's plugin, otherwise 403.
fn require_plugin(auth: &AuthUser, group: &str) -> AppResult<()> {
    if can_use(auth, group) {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

/// Saves a service's settings. For a secret key an empty string deletes the value.
#[utoipa::path(
    put,
    path = "/me/integrations/{group}",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path)),
    request_body = UpdateSettings,
    responses((status = 200, body = Vec<SettingsGroup>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn update_integration(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(group): Path<String>,
    Json(req): Json<UpdateSettings>,
) -> AppResult<Json<Vec<SettingsGroup>>> {
    require_plugin(&auth, &group)?;
    user_settings::update(&state, auth.user_id, &group, &req.values).await?;
    Ok(Json(usable(
        &auth,
        user_settings::describe(&state, auth.user_id).await?,
    )))
}

/// Verification (e.g. sign-in with a token), optionally with unsaved values from the form.
#[utoipa::path(
    post,
    path = "/me/integrations/{group}/test",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path)),
    request_body(content = Option<UpdateSettings>),
    responses((status = 200, body = CheckReport), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn test_integration(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(group): Path<String>,
    body: Option<Json<UpdateSettings>>,
) -> AppResult<Json<CheckReport>> {
    require_plugin(&auth, &group)?;
    let values = body.map(|Json(b)| b.values).unwrap_or_default();
    Ok(Json(
        user_settings::check(&state, auth.user_id, &group, &values).await?,
    ))
}

/// Disconnects a service: deletes all of the user's settings for the group.
#[utoipa::path(
    delete,
    path = "/me/integrations/{group}",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn disconnect_integration(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(group): Path<String>,
) -> AppResult<StatusCode> {
    require_plugin(&auth, &group)?;
    user_settings::clear(&state, auth.user_id, &group).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- linking an account with a service (sign-in by code) ----------

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AccountStateDto {
    Disconnected,
    Pending,
    Connected,
    Expired,
    Denied,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AccountStatusDto {
    pub state: AccountStateDto,
    /// Account name at the service.
    pub account: Option<String>,
    pub message: Option<String>,
}

impl From<kinovna_extensions::host::AccountStatus> for AccountStatusDto {
    fn from(s: kinovna_extensions::host::AccountStatus) -> Self {
        use kinovna_extensions::host::AccountState as S;
        Self {
            state: match s.state {
                S::Disconnected => AccountStateDto::Disconnected,
                S::Pending => AccountStateDto::Pending,
                S::Connected => AccountStateDto::Connected,
                S::Expired => AccountStateDto::Expired,
                S::Denied => AccountStateDto::Denied,
            },
            account: s.account,
            message: s.message,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AccountLinkStartDto {
    /// Service page where the user enters the code.
    pub verification_url: String,
    pub user_code: String,
    /// Code validity (seconds).
    pub expires_in: u64,
    /// How often to poll for the result (seconds).
    pub interval: u64,
}

/// State of the account link with a service.
#[utoipa::path(
    get,
    path = "/me/integrations/{group}/account",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path)),
    responses((status = 200, body = AccountStatusDto), (status = 404, body = Problem), (status = 503, body = Problem))
)]
pub async fn account_status(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(group): Path<String>,
) -> AppResult<Json<AccountStatusDto>> {
    require_plugin(&auth, &group)?;
    Ok(Json(
        user_settings::account_status(&state, auth.user_id, &group)
            .await?
            .into(),
    ))
}

/// Start of linking: a code the user enters on the service's page.
#[utoipa::path(
    post,
    path = "/me/integrations/{group}/account",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path)),
    responses((status = 200, body = AccountLinkStartDto), (status = 404, body = Problem), (status = 503, body = Problem))
)]
pub async fn account_start(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(group): Path<String>,
) -> AppResult<Json<AccountLinkStartDto>> {
    require_plugin(&auth, &group)?;
    let s = user_settings::account_start(&state, auth.user_id, &group).await?;
    Ok(Json(AccountLinkStartDto {
        verification_url: s.verification_url,
        user_code: s.user_code,
        expires_in: s.expires_in,
        interval: s.interval,
    }))
}

/// Result of linking (poll after `interval` seconds while `pending`).
#[utoipa::path(
    post,
    path = "/me/integrations/{group}/account/poll",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path)),
    responses((status = 200, body = AccountStatusDto), (status = 404, body = Problem), (status = 503, body = Problem))
)]
pub async fn account_poll(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(group): Path<String>,
) -> AppResult<Json<AccountStatusDto>> {
    require_plugin(&auth, &group)?;
    Ok(Json(
        user_settings::account_poll(&state, auth.user_id, &group)
            .await?
            .into(),
    ))
}

// ---------- default audio and subtitle languages ----------

/// Default audio and subtitle languages and when to turn subtitles on (applies on all devices; a choice
/// for a specific title takes precedence).
#[utoipa::path(
    get,
    path = "/me/track-preferences",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = TrackPreferences), (status = 401, body = Problem))
)]
pub async fn track_preferences(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<TrackPreferences>> {
    Ok(Json(track_prefs::get(&state, auth.user_id).await?))
}

/// Saves default audio and subtitle languages (ISO 639-1 and 639-2 codes; returns them normalized).
#[utoipa::path(
    put,
    path = "/me/track-preferences",
    tag = TAG,
    security(("bearer" = [])),
    request_body = TrackPreferences,
    responses((status = 200, body = TrackPreferences), (status = 401, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_track_preferences(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(prefs): Json<TrackPreferences>,
) -> AppResult<Json<TrackPreferences>> {
    Ok(Json(track_prefs::save(&state, auth.user_id, prefs).await?))
}

/// Appearance of the user's text subtitles (size, color, outline, position); applies in all
/// apps.
#[utoipa::path(
    get,
    path = "/me/subtitle-style",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = SubtitleStyle), (status = 401, body = Problem))
)]
pub async fn subtitle_style(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<SubtitleStyle>> {
    Ok(Json(track_prefs::style(&state, auth.user_id).await?))
}

/// Saves the subtitle appearance.
#[utoipa::path(
    put,
    path = "/me/subtitle-style",
    tag = TAG,
    security(("bearer" = [])),
    request_body = SubtitleStyle,
    responses((status = 200, body = SubtitleStyle), (status = 401, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_subtitle_style(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(style): Json<SubtitleStyle>,
) -> AppResult<Json<SubtitleStyle>> {
    Ok(Json(
        track_prefs::save_style(&state, auth.user_id, style).await?,
    ))
}
