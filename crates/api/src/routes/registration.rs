//! User registration: invitation links from an administrator and open registration (settings
//! `auth.registration_*`), optionally waiting for approval.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration as StdDuration, Instant};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::invites::{self, InviteRow, NewInvite};
use kinovna_db::users;
use kinovna_domain::auth::{new_invite_code, valid_invite_code};
use kinovna_domain::permissions::{ADMIN_ROLE, USER_ROLE, keys as permission};
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::notify::Notify;
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, ClientIp, perm};
use crate::dto::{DeviceInfo, TokenResponse};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::admin_users::{check_username, hash_new_password};
use crate::services::sessions::{Origin, create_device, issue_tokens};
use crate::services::{i18n, notifications, roles};
use crate::state::AppState;

pub const TAG: &str = "registration";

/// Registration attempts from one address in [`ATTEMPT_WINDOW`].
const MAX_ATTEMPTS: usize = 10;
const ATTEMPT_WINDOW: StdDuration = StdDuration::from_secs(15 * 60);

/// Recent registration attempts by client address (in memory, enough against scripted sign-ups).
static ATTEMPTS: LazyLock<Mutex<HashMap<String, Vec<Instant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Counts an attempt; too many from one address in the window = `429`.
fn throttle(ip: &ClientIp) -> AppResult<()> {
    let key = ip.0.clone().unwrap_or_default();
    let now = Instant::now();
    let mut map = ATTEMPTS.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, list| {
        list.retain(|t| now.duration_since(*t) < ATTEMPT_WINDOW);
        !list.is_empty()
    });
    let list = map.entry(key).or_default();
    if list.len() >= MAX_ATTEMPTS {
        let oldest = list.first().copied().unwrap_or(now);
        let wait = ATTEMPT_WINDOW.saturating_sub(now.duration_since(oldest));
        return Err(AppError::TooManyRequests {
            retry_after_secs: wait.as_secs().max(1),
        });
    }
    list.push(now);
    Ok(())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct RegistrationQuery {
    /// Invitation code from the link; the answer says whether it still works.
    pub invite: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RegistrationInfo {
    /// Anyone can register (the sign-in page shows the link).
    pub open: bool,
    /// A self-registered account waits for an administrator's approval.
    pub approval: bool,
    /// The invitation from the query still creates accounts; `null` without `invite`.
    pub invite_valid: Option<bool>,
}

/// Whether and how a new account can be created (public, for the sign-in and registration page).
#[utoipa::path(
    get,
    path = "/auth/registration",
    tag = TAG,
    params(RegistrationQuery),
    responses((status = 200, body = RegistrationInfo))
)]
pub async fn registration_info(
    State(state): State<AppState>,
    Query(query): Query<RegistrationQuery>,
) -> AppResult<Json<RegistrationInfo>> {
    let settings = state.settings().snapshot();
    let invite_valid = match query.invite.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(code) if !valid_invite_code(code) => Some(false),
        Some(code) => Some(
            invites::find_by_code(state.db(), code)
                .await?
                .is_some_and(|i| i.usable(OffsetDateTime::now_utc())),
        ),
    };
    Ok(Json(RegistrationInfo {
        open: settings.bool(keys::REGISTRATION_OPEN),
        approval: settings.bool(keys::REGISTRATION_APPROVAL),
        invite_valid,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct RegisterRequest {
    pub username: String,
    pub password: String,
    /// Invitation code; without it only open registration works.
    #[serde(default)]
    pub invite: Option<String>,
    pub device: DeviceInfo,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegisterPendingStatus {
    Pending,
}

#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RegisterActiveStatus {
    Active,
}

/// The account waits for an administrator's approval; sign-in works after it.
#[derive(Debug, Serialize, ToSchema)]
pub struct RegisterPending {
    pub status: RegisterPendingStatus,
    /// The registered name (sign-in after approval).
    pub username: String,
}

/// The account is active: tokens for the device (signed in right away).
#[derive(Debug, Serialize, ToSchema)]
pub struct RegisterActive {
    pub status: RegisterActiveStatus,
    #[serde(flatten)]
    pub tokens: TokenResponse,
}

/// Result of registration by `status`.
#[derive(Debug, Serialize, ToSchema)]
#[serde(untagged)]
#[schema(discriminator(property_name = "status", mapping(
    ("pending" = "#/components/schemas/RegisterPending"),
    ("active" = "#/components/schemas/RegisterActive")
)))]
pub enum RegisterResponse {
    Pending(RegisterPending),
    Active(Box<RegisterActive>),
}

/// Role of a self-registered account: never the administrator, unknown = `user`.
async fn open_role(state: &AppState, role: String) -> AppResult<String> {
    if role != ADMIN_ROLE && roles::exists(state, &role).await? {
        Ok(role)
    } else {
        Ok(USER_ROLE.to_owned())
    }
}

/// New account by an invitation link or by open registration (public). An invitation gives the
/// role and access from the link and the account works right away; open registration takes them
/// from the settings and may wait for approval.
#[utoipa::path(
    post,
    path = "/auth/register",
    tag = TAG,
    request_body = RegisterRequest,
    responses(
        (status = 201, body = RegisterResponse),
        (status = 403, body = Problem, description = "Registration is closed"),
        (status = 409, body = Problem, description = "The name is taken"),
        (status = 410, body = Problem, description = "The invitation expired or was used up"),
        (status = 422, body = Problem),
        (status = 429, body = Problem),
    )
)]
pub async fn register(
    State(state): State<AppState>,
    ip: ClientIp,
    Json(req): Json<RegisterRequest>,
) -> AppResult<(StatusCode, Json<RegisterResponse>)> {
    throttle(&ip)?;
    req.device.validate("device")?;
    let username = req.username.trim().to_owned();
    check_username(&username)?;
    let invite_code = req
        .invite
        .as_deref()
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_owned);
    let settings = state.settings().snapshot();
    if invite_code.is_none() && !settings.bool(keys::REGISTRATION_OPEN) {
        return Err(AppError::Forbidden);
    }
    let hash = hash_new_password(req.password).await?;
    let now = OffsetDateTime::now_utc();
    let id = Uuid::now_v7();

    let mut tx = state.db().begin().await?;
    let (role, pending, access_days) = match &invite_code {
        Some(code) => {
            let gone = || AppError::Gone("the invitation is no longer valid".into());
            if !valid_invite_code(code) {
                return Err(gone());
            }
            let invite: InviteRow = invites::find_by_code_for_update(&mut *tx, code)
                .await?
                .filter(|i| i.usable(now))
                .ok_or_else(gone)?;
            invites::add_use(&mut *tx, invite.id).await?;
            (invite.role, false, invite.access_days.map(i64::from))
        }
        None => (
            open_role(&state, settings.str(keys::REGISTRATION_ROLE)).await?,
            settings.bool(keys::REGISTRATION_APPROVAL),
            Some(settings.int(keys::REGISTRATION_ACCESS_DAYS)),
        ),
    };
    let access_until = access_days
        .filter(|d| *d > 0)
        .map(|d| now + Duration::days(d));
    let new_user = users::NewRegistered {
        id,
        username: &username,
        password_hash: &hash,
        role: &role,
        pending,
        access_until,
        now,
    };
    match users::insert_registered(&mut *tx, &new_user).await {
        Ok(()) => {}
        Err(err) if kinovna_db::is_unique_violation(&err) => {
            return Err(AppError::Conflict(
                "a user with this name already exists".into(),
            ));
        }
        Err(err) => return Err(err.into()),
    }

    let response = if pending {
        RegisterResponse::Pending(RegisterPending {
            status: RegisterPendingStatus::Pending,
            username: username.clone(),
        })
    } else {
        let user = users::get(&mut *tx, id).await?.ok_or(AppError::NotFound)?;
        let device_id = create_device(&mut tx, id, &req.device, Origin::Login, now).await?;
        if let Some(addr) = &ip.0 {
            kinovna_db::devices::set_ip(&mut *tx, device_id, addr).await?;
        }
        let tokens = issue_tokens(&state, &mut tx, user, device_id, now).await?;
        RegisterResponse::Active(Box::new(RegisterActive {
            status: RegisterActiveStatus::Active,
            tokens,
        }))
    };
    tx.commit().await?;

    tracing::info!(user_id = %id, invited = invite_code.is_some(), pending, "registration");
    state.events().publish(
        None,
        EventPayload::UserCreated {
            created_user_id: id,
        },
    );
    if pending {
        notify_approval(&state, &username);
    }
    Ok((StatusCode::CREATED, Json(response)))
}

/// Tells user managers that an account waits for approval.
fn notify_approval(state: &AppState, username: &str) {
    let lang = i18n::default_language(state);
    let title = match lang.as_str() {
        "cs" => "Nová registrace čeká na schválení",
        "sk" => "Nová registrácia čaká na schválenie",
        _ => "New registration waits for approval",
    }
    .to_owned();
    let notify = Notify {
        users: Vec::new(),
        permission: Some(permission::USERS_MANAGE.to_owned()),
        except: Vec::new(),
        title,
        body: Some(username.to_owned()),
        link: Some("/admin/users".to_owned()),
    };
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = notifications::send(&state, "core", notify).await {
            tracing::warn!(error = %err, "registration notification failed");
        }
    });
}

#[derive(Debug, Serialize, ToSchema)]
pub struct InviteDto {
    pub id: Uuid,
    /// Code for the link `/register?invite=<code>`.
    pub code: String,
    pub role: String,
    pub note: Option<String>,
    /// `null` = unlimited.
    pub max_uses: Option<i32>,
    pub uses: i32,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<OffsetDateTime>,
    /// Access of new accounts in days; `null` = unrestricted.
    pub access_days: Option<i32>,
    /// The link still creates accounts.
    pub usable: bool,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

impl InviteDto {
    fn new(row: InviteRow, now: OffsetDateTime) -> Self {
        Self {
            usable: row.usable(now),
            id: row.id,
            code: row.code,
            role: row.role,
            note: row.note,
            max_uses: row.max_uses,
            uses: row.uses,
            expires_at: row.expires_at,
            access_days: row.access_days,
            created_at: row.created_at,
        }
    }
}

/// Invitation links.
#[utoipa::path(get, path = "/admin/invites", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<InviteDto>), (status = 403, body = Problem)))]
pub async fn list_invites(
    State(state): State<AppState>,
    _admin: Allowed<perm::Users>,
) -> AppResult<Json<Vec<InviteDto>>> {
    let now = OffsetDateTime::now_utc();
    Ok(Json(
        invites::list(state.db())
            .await?
            .into_iter()
            .map(|r| InviteDto::new(r, now))
            .collect(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateInvite {
    /// Role key of new accounts.
    #[schema(example = "user")]
    pub role: String,
    #[serde(default)]
    pub note: Option<String>,
    /// How many accounts the link creates; `null` = unlimited.
    #[serde(default)]
    pub max_uses: Option<i32>,
    /// Link validity in days; `null` = never expires.
    #[serde(default)]
    pub valid_days: Option<i32>,
    /// Access of new accounts in days; `null` = unrestricted.
    #[serde(default)]
    pub access_days: Option<i32>,
}

/// New invitation link.
#[utoipa::path(
    post,
    path = "/admin/invites",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateInvite,
    responses((status = 201, body = InviteDto), (status = 422, body = Problem))
)]
pub async fn create_invite(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Users>,
    Json(req): Json<CreateInvite>,
) -> AppResult<(StatusCode, Json<InviteDto>)> {
    if !roles::exists(&state, &req.role).await? {
        return Err(AppError::field("role", "role does not exist"));
    }
    let positive = |field: &str, value: Option<i32>, max: i32| match value {
        Some(v) if !(1..=max).contains(&v) => Err(AppError::field(
            field,
            format!("must be between 1 and {max}"),
        )),
        _ => Ok(()),
    };
    positive("max_uses", req.max_uses, 10_000)?;
    positive("valid_days", req.valid_days, 3650)?;
    positive("access_days", req.access_days, 3650)?;
    let note: Option<String> = req
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(|n| n.chars().take(200).collect());
    let now = OffsetDateTime::now_utc();
    let id = Uuid::now_v7();
    let code = new_invite_code();
    invites::insert(
        state.db(),
        &NewInvite {
            id,
            code: &code,
            role: &req.role,
            note: note.as_deref(),
            max_uses: req.max_uses,
            expires_at: req.valid_days.map(|d| now + Duration::days(d.into())),
            access_days: req.access_days,
            created_by: admin.user_id,
            created_at: now,
        },
    )
    .await?;
    let row = invites::find_by_code(state.db(), &code)
        .await?
        .ok_or(AppError::NotFound)?;
    Ok((StatusCode::CREATED, Json(InviteDto::new(row, now))))
}

/// Cancels an invitation link (accounts created by it stay).
#[utoipa::path(
    delete,
    path = "/admin/invites/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn delete_invite(
    State(state): State<AppState>,
    _admin: Allowed<perm::Users>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    if !invites::delete(state.db(), id).await? {
        return Err(AppError::NotFound);
    }
    Ok(StatusCode::NO_CONTENT)
}
