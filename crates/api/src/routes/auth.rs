//! Sign-in, refresh tokens and TV code pairing (server spec 5.15).

use std::sync::LazyLock;

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use kinovna_db::{devices, users};
use kinovna_domain::auth::{
    hash_password, needs_rehash, new_pairing_code, normalize_pairing_code, refresh_token_hash,
    verify_password,
};
use kinovna_domain::permissions::keys as permission;
use kinovna_domain::settings::keys;
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{AuthUser, ClientIp};
use crate::dto::{DeviceInfo, Platform, TokenResponse};
use crate::error::{AppError, AppResult, Problem};
use crate::services::sessions::{Origin, create_device, issue_tokens};
use crate::state::AppState;

pub const TAG: &str = "auth";

/// Hash for comparison with a nonexistent user (same response time).
static DUMMY_HASH: LazyLock<String> =
    LazyLock::new(|| hash_password("kinovna-dummy-password").expect("argon2"));

fn invalid_credentials() -> AppError {
    AppError::unauthorized("invalid_credentials", "invalid username or password")
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
    pub device: DeviceInfo,
}

/// Sign-in with name and password. Creates a new device.
#[utoipa::path(
    post,
    path = "/auth/login",
    tag = TAG,
    request_body = LoginRequest,
    responses(
        (status = 200, body = TokenResponse),
        (status = 401, body = Problem, description = "`invalid_credentials`, `approval_pending`"),
        (status = 422, body = Problem),
    )
)]
pub async fn login(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<LoginRequest>,
) -> AppResult<Json<TokenResponse>> {
    req.device.validate("device")?;
    let user = users::find_by_username(state.db(), req.username.trim()).await?;
    let password = req.password;
    let (user, rehashed, pending) = tokio::task::spawn_blocking(move || {
        let hash = user
            .as_ref()
            .map_or(DUMMY_HASH.as_str(), |u| u.password_hash.as_str());
        let valid = verify_password(&password, hash);
        // a registration waiting for approval: told only to whoever knows the password
        let pending = valid && user.as_ref().is_some_and(|u| u.approval_pending);
        // an account profile does not sign in with a password (it is switched to from the account)
        let user = user.filter(|u| valid && !u.disabled && u.owner_id.is_none());
        // password imported from Jellyfin: stored as argon2id after sign-in
        let rehashed = user
            .as_ref()
            .filter(|u| needs_rehash(&u.password_hash))
            .and_then(|_| hash_password(&password).ok());
        (user, rehashed, pending)
    })
    .await
    .map_err(AppError::internal)?;
    if pending {
        return Err(AppError::unauthorized(
            "approval_pending",
            "the account is waiting for an administrator's approval",
        ));
    }
    let user = user.ok_or_else(invalid_credentials)?;
    if let Some(hash) = rehashed {
        users::set_password(state.db(), user.id, &hash).await?;
        tracing::info!(user_id = %user.id, "imported password rehashed");
    }

    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let device_id = create_device(&mut tx, user.id, &req.device, Origin::Login, now).await?;
    record_ip(&mut tx, device_id, &ip).await?;
    let tokens = issue_tokens(&state, &mut tx, user, device_id, now).await?;
    tx.commit().await?;
    tracing::info!(user_id = %tokens.user.id, %device_id, "login");
    Ok(Json(tokens))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct RefreshRequest {
    pub refresh_token: String,
    /// Current app version; the device stores it (changes after a client update).
    /// Without it the version is taken from the `User-Agent` header of the form `Kinovna-<platform>/<version>`.
    #[serde(default)]
    pub app_version: Option<String>,
}

/// Version from the `User-Agent` of Kinovna clients (`Kinovna-android/0.1.16 (Android 14)`).
fn version_from_user_agent(headers: &HeaderMap) -> Option<String> {
    let ua = headers.get(header::USER_AGENT)?.to_str().ok()?;
    let rest = ua.strip_prefix("Kinovna-")?;
    let (_, rest) = rest.split_once('/')?;
    let version = rest.split_whitespace().next()?;
    Some(version.to_owned())
}

/// Version reported by the client, only of a sane shape (digits, letters, `.`, `-`, `+`).
fn reported_version(req: Option<&str>, headers: &HeaderMap) -> Option<String> {
    let version = match req.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => v.to_owned(),
        None => version_from_user_agent(headers)?,
    };
    let valid = version.len() <= 32
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'));
    valid.then_some(version)
}

/// Stores the client's address with the device (device management shows it).
async fn record_ip(
    tx: &mut sqlx::MySqlConnection,
    device_id: Uuid,
    ip: &ClientIp,
) -> sqlx::Result<()> {
    match &ip.0 {
        Some(ip) => devices::set_ip(tx, device_id, ip).await,
        None => Ok(()),
    }
}

/// How long after an exchange the same refresh token may arrive again without signing the device out:
/// concurrent refreshes (several browser windows, several requests at once) send the same token. Applies only
/// to a device that is still signed in (after sign-out the token is not accepted).
const REFRESH_REUSE_GRACE: Duration = Duration::seconds(30);

/// Exchange of a refresh token for new tokens. The old token stops being valid; reusing it
/// signs out the whole device (`refresh_token_reused`).
#[utoipa::path(
    post,
    path = "/auth/refresh",
    tag = TAG,
    request_body = RefreshRequest,
    responses(
        (status = 200, body = TokenResponse),
        (status = 401, body = Problem, description = "`invalid_refresh_token`, `refresh_token_expired`, `refresh_token_reused`"),
    )
)]
pub async fn refresh(
    State(state): State<AppState>,
    ip: ClientIp,
    headers: HeaderMap,
    Json(req): Json<RefreshRequest>,
) -> AppResult<Json<TokenResponse>> {
    let invalid = || AppError::unauthorized("invalid_refresh_token", "invalid refresh token");
    let hash = refresh_token_hash(req.refresh_token.trim());
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let token = devices::find_refresh_token_for_update(&mut *tx, &hash)
        .await?
        .ok_or_else(invalid)?;

    if let Some(revoked_at) = token.revoked_at
        && !(now - revoked_at < REFRESH_REUSE_GRACE
            && token.expires_at > now
            && devices::has_active_token(&mut *tx, token.device_id, now).await?)
    {
        // Reused token: someone may have stolen it. The whole device is signed out.
        devices::revoke_device_tokens(&mut *tx, token.device_id, now).await?;
        tx.commit().await?;
        tracing::warn!(device_id = %token.device_id, "refresh token reuse detected, device revoked");
        return Err(AppError::unauthorized(
            "refresh_token_reused",
            "token has already been used; the device has been signed out",
        ));
    }
    if token.expires_at <= now {
        return Err(AppError::unauthorized(
            "refresh_token_expired",
            "session has expired",
        ));
    }
    let device = devices::get(&mut *tx, token.device_id)
        .await?
        .ok_or_else(invalid)?;
    let user = users::get(&mut *tx, device.user_id)
        .await?
        .filter(|u| !u.disabled)
        .ok_or_else(invalid)?;

    devices::revoke_refresh_token(&mut *tx, token.id, now).await?;
    record_ip(&mut tx, device.id, &ip).await?;
    if let Some(version) = reported_version(req.app_version.as_deref(), &headers) {
        devices::set_app_version(&mut *tx, device.id, &version).await?;
    }
    let tokens = issue_tokens(&state, &mut tx, user, device.id, now).await?;
    tx.commit().await?;
    Ok(Json(tokens))
}

/// Device sign-out: invalidates its refresh tokens.
#[utoipa::path(
    post,
    path = "/auth/logout",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 204), (status = 401, body = Problem))
)]
pub async fn logout(State(state): State<AppState>, user: AuthUser) -> AppResult<StatusCode> {
    devices::revoke_device_tokens(state.db(), user.device_id, OffsetDateTime::now_utc()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PairStartRequest {
    pub device_name: String,
    pub platform: Platform,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PairStartResponse {
    /// Code the user enters on the web or on a phone.
    #[schema(example = "K7Q2PM")]
    pub code: String,
    /// Code validity in seconds.
    pub expires_in: i64,
    /// Recommended interval for calling `/auth/pair/poll` in seconds.
    pub interval: u32,
}

const POLL_INTERVAL_SECONDS: u32 = 5;
/// After approval the TV has at least this much time to pick up the tokens (even if the code expires meanwhile).
const COLLECT_GRACE: Duration = Duration::minutes(2);
/// After pickup the TV may repeat the request (lost response) and gets new tokens.
const RETRY_GRACE: Duration = Duration::minutes(2);

/// Start of TV pairing: returns a code to show on screen.
#[utoipa::path(
    post,
    path = "/auth/pair/start",
    tag = TAG,
    request_body = PairStartRequest,
    responses((status = 200, body = PairStartResponse), (status = 422, body = Problem))
)]
pub async fn pair_start(
    State(state): State<AppState>,
    Json(req): Json<PairStartRequest>,
) -> AppResult<Json<PairStartResponse>> {
    let device = DeviceInfo {
        name: req.device_name,
        platform: req.platform,
        app_version: None,
    };
    device.validate("device")?;
    let now = OffsetDateTime::now_utc();
    let ttl = Duration::minutes(state.settings().snapshot().int(keys::PAIRING_CODE_MINUTES));
    devices::delete_expired_pairings(state.db(), now).await?;

    for _ in 0..5 {
        let code = new_pairing_code();
        match devices::insert_pairing(
            state.db(),
            &code,
            device.name.trim(),
            device.platform.as_str(),
            now + ttl,
        )
        .await
        {
            Ok(()) => {
                return Ok(Json(PairStartResponse {
                    code,
                    expires_in: ttl.whole_seconds(),
                    interval: POLL_INTERVAL_SECONDS,
                }));
            }
            Err(err) if kinovna_db::is_unique_violation(&err) => continue,
            Err(err) => return Err(err.into()),
        }
    }
    Err(AppError::Unavailable(
        "failed to generate a pairing code".into(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PairCodeRequest {
    pub code: String,
}

fn parse_code(code: &str) -> AppResult<String> {
    normalize_pairing_code(code).ok_or_else(|| AppError::field("code", "invalid pairing code"))
}

/// Approval of a pairing code by a signed-in user (web, phone).
#[utoipa::path(
    post,
    path = "/auth/pair/approve",
    tag = TAG,
    security(("bearer" = [])),
    request_body = PairCodeRequest,
    responses(
        (status = 204),
        (status = 404, body = Problem, description = "Code does not exist"),
        (status = 409, body = Problem, description = "Code has already been approved"),
        (status = 410, body = Problem, description = "Code has expired"),
    )
)]
pub async fn pair_approve(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<PairCodeRequest>,
) -> AppResult<StatusCode> {
    if !user.can(permission::DEVICES_PAIR) {
        return Err(AppError::Forbidden);
    }
    let code = parse_code(&req.code)?;
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let pairing = devices::get_pairing_for_update(&mut *tx, &code)
        .await?
        .ok_or(AppError::NotFound)?;
    if pairing.expires_at <= now {
        return Err(AppError::Gone("pairing code has expired".into()));
    }
    if pairing.approved_by.is_some() {
        return Err(AppError::Conflict("code has already been approved".into()));
    }
    devices::approve_pairing(&mut *tx, &code, user.user_id, now + COLLECT_GRACE).await?;
    tx.commit().await?;
    tracing::info!(user_id = %user.user_id, device = %pairing.device_name, "pairing approved");
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PairPendingStatus {
    Pending,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PairApprovedStatus {
    Approved,
}

/// Nobody has approved the code yet.
#[derive(Debug, Serialize, ToSchema)]
pub struct PairPending {
    pub status: PairPendingStatus,
}

/// Approved: tokens for the TV. A repeated request within 2 min issues new tokens (the earlier ones stop being valid).
#[derive(Debug, Serialize, ToSchema)]
pub struct PairApproved {
    pub status: PairApprovedStatus,
    #[serde(flatten)]
    pub tokens: TokenResponse,
}

/// Result of the TV's request by `status` (discriminator for client generators).
#[derive(Debug, Serialize, ToSchema)]
#[serde(untagged)]
#[schema(discriminator(property_name = "status", mapping(
    ("pending" = "#/components/schemas/PairPending"),
    ("approved" = "#/components/schemas/PairApproved")
)))]
pub enum PairPollResponse {
    Pending(PairPending),
    Approved(Box<PairApproved>),
}

/// TV request whether the code has been approved yet. The user's device is created only here, on pickup
/// of the tokens; 410 = the code expired or lapsed (blocked user, deleted device), the TV
/// requests a new one.
#[utoipa::path(
    post,
    path = "/auth/pair/poll",
    tag = TAG,
    request_body = PairCodeRequest,
    responses(
        (status = 200, body = PairPollResponse),
        (status = 404, body = Problem),
        (status = 410, body = Problem, description = "Code has expired"),
    )
)]
pub async fn pair_poll(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<PairCodeRequest>,
) -> AppResult<Json<PairPollResponse>> {
    let code = parse_code(&req.code)?;
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let pairing = devices::get_pairing_for_update(&mut *tx, &code)
        .await?
        .ok_or(AppError::NotFound)?;
    if pairing.expires_at <= now {
        devices::delete_pairing(&mut *tx, &code).await?;
        tx.commit().await?;
        return Err(AppError::Gone("pairing code has expired".into()));
    }
    let Some(user_id) = pairing.approved_by else {
        return Ok(Json(PairPollResponse::Pending(PairPending {
            status: PairPendingStatus::Pending,
        })));
    };
    // the user was blocked or deleted meanwhile: the code lapses, the TV requests a new one
    let Some(user) = users::get(&mut *tx, user_id).await?.filter(|u| !u.disabled) else {
        devices::delete_pairing(&mut *tx, &code).await?;
        tx.commit().await?;
        return Err(AppError::Gone("pairing is no longer valid".into()));
    };
    let device_id = match pairing.device_id {
        // repeated request (the response was lost): new tokens for the same device, earlier ones are invalid
        Some(device_id) => {
            if devices::get(&mut *tx, device_id).await?.is_none() {
                devices::delete_pairing(&mut *tx, &code).await?;
                tx.commit().await?;
                return Err(AppError::Gone("paired device was removed".into()));
            }
            devices::delete_device_tokens(&mut *tx, device_id).await?;
            device_id
        }
        None => {
            let platform = Platform::parse(&pairing.platform)
                .ok_or_else(|| AppError::BadRequest("unknown platform".into()))?;
            let device = DeviceInfo {
                name: pairing.device_name,
                platform,
                app_version: None,
            };
            create_device(&mut tx, user_id, &device, Origin::Pairing, now).await?
        }
    };
    let tokens = issue_tokens(&state, &mut tx, user, device_id, now).await?;
    devices::collect_pairing(&mut *tx, &code, device_id, now + RETRY_GRACE).await?;
    record_ip(&mut tx, device_id, &ip).await?;
    tx.commit().await?;
    tracing::info!(%user_id, %device_id, "pairing collected");
    Ok(Json(PairPollResponse::Approved(Box::new(PairApproved {
        status: PairApprovedStatus::Approved,
        tokens,
    }))))
}
