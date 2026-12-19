//! Profiles under one account (who is watching) and parental lock. Profiles are managed by the account's
//! main user; any account profile may switch to any other. A locked title
//! in a restricted profile is unlocked by the account PIN.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_db::profiles::{self as db, NewProfile, ProfileRow, Restriction};
use kinovna_db::{devices, users};
use kinovna_domain::auth::verify_password;
use kinovna_domain::permissions::{ADMIN_ROLE, USER_ROLE};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::dto::TokenResponse;
use crate::error::{AppError, AppResult, Problem};
use crate::services::avatars;
use crate::services::profiles as svc;
use crate::services::sessions::issue_tokens;
use crate::state::AppState;

pub const TAG: &str = "profiles";

/// Most profiles per account (besides the main one).
const MAX_PROFILES: usize = 10;

/// Content restrictions of a profile: titles above the limit are hidden (`hide_locked`) or visible with a lock
/// and play after entering the PIN.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RestrictionDto {
    /// Highest age without a lock (`null` = no age restriction).
    pub max_age: Option<u8>,
    /// Titles without an age rating have no lock.
    #[serde(default = "yes")]
    pub allow_unrated: bool,
    /// Adult content (erotica, porn) is locked.
    #[serde(default)]
    pub block_adult: bool,
    /// Locked genres (names as in the library, in any language).
    #[serde(default)]
    pub blocked_genres: Vec<String>,
    /// Locked titles are left out of the library, Home, search and lists (a title unlocked with the PIN is visible).
    #[serde(default = "yes")]
    pub hide_locked: bool,
}

fn yes() -> bool {
    true
}

impl From<Restriction> for RestrictionDto {
    fn from(r: Restriction) -> Self {
        Self {
            max_age: r.max_age,
            allow_unrated: r.allow_unrated,
            block_adult: r.block_adult,
            blocked_genres: r.blocked_genres,
            hide_locked: r.hide_locked,
        }
    }
}

impl RestrictionDto {
    fn validate(self) -> AppResult<Restriction> {
        if self.max_age.is_some_and(|a| a > 21) {
            return Err(AppError::field("restriction.max_age", "age must be 0–21"));
        }
        let mut genres: Vec<String> = Vec::new();
        for g in self.blocked_genres {
            let g = g.trim();
            if g.is_empty() || g.chars().count() > 64 {
                return Err(AppError::field(
                    "restriction.blocked_genres",
                    "genre must be 1–64 characters",
                ));
            }
            if !genres.iter().any(|x| x == g) {
                genres.push(g.to_owned());
            }
        }
        if genres.len() > 50 {
            return Err(AppError::field(
                "restriction.blocked_genres",
                "at most 50 genres",
            ));
        }
        Ok(Restriction {
            max_age: self.max_age,
            allow_unrated: self.allow_unrated,
            block_adult: self.block_adult,
            blocked_genres: genres,
            hide_locked: self.hide_locked,
        })
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfileDto {
    pub id: Uuid,
    /// Profile name.
    pub name: String,
    /// Avatar color (`#rrggbb`), `null` = default.
    pub avatar_color: Option<String>,
    /// Profile picture (`/api/v1/avatars/…`), `null` = the color circle with the initial.
    pub avatar_url: Option<String>,
    /// Main user of the account (manages profiles and the PIN, has no restrictions).
    pub owner: bool,
    /// The profile has content restrictions (parental lock).
    pub restricted: bool,
    pub restriction: RestrictionDto,
}

impl From<ProfileRow> for ProfileDto {
    fn from(p: ProfileRow) -> Self {
        let restriction = p.restriction();
        Self {
            name: profile_name(&p),
            id: p.id,
            avatar_color: p.avatar_color,
            avatar_url: p.avatar_image.as_deref().map(avatars::url),
            owner: p.owner_id.is_none(),
            restricted: !restriction.is_none(),
            restriction: restriction.into(),
        }
    }
}

/// Profile name: the chosen one, otherwise the username.
pub fn profile_name(p: &ProfileRow) -> String {
    p.display_name.clone().unwrap_or_else(|| p.username.clone())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ProfilesDto {
    /// Account (ID of the main user).
    pub account_id: Uuid,
    /// Current profile.
    pub current_id: Uuid,
    /// The signed-in user is the account's main user and may manage profiles.
    pub can_manage: bool,
    /// The account has a PIN set.
    pub has_pin: bool,
    /// Main user first, then profiles by creation.
    pub profiles: Vec<ProfileDto>,
}

/// Profiles of the signed-in user's account.
#[utoipa::path(get, path = "/profiles", operation_id = "list_profiles", tag = TAG, security(("bearer" = [])), responses((status = 200, body = ProfilesDto), (status = 401, body = Problem)))]
pub async fn list(State(state): State<AppState>, auth: AuthUser) -> AppResult<Json<ProfilesDto>> {
    let me = svc::profile(&state, auth.user_id).await?;
    let account_id = me.account_id();
    let profiles = db::of_account(state.db(), account_id).await?;
    Ok(Json(ProfilesDto {
        account_id,
        current_id: me.id,
        can_manage: me.owner_id.is_none(),
        has_pin: db::pin_hash(state.db(), account_id).await?.is_some(),
        profiles: profiles.into_iter().map(Into::into).collect(),
    }))
}

/// The signed-in user is the account's main user (profile and PIN management), otherwise 403.
async fn require_owner(state: &AppState, auth: &AuthUser) -> AppResult<ProfileRow> {
    let me = svc::profile(state, auth.user_id).await?;
    if me.owner_id.is_some() {
        return Err(AppError::Forbidden);
    }
    Ok(me)
}

/// Profile of the signed-in user's account (otherwise 404).
async fn account_profile(state: &AppState, account_id: Uuid, id: Uuid) -> AppResult<ProfileRow> {
    db::get(state.db(), id)
        .await?
        .filter(|p| p.account_id() == account_id)
        .ok_or(AppError::NotFound)
}

fn check_name(name: &str) -> AppResult<String> {
    let name = name.trim();
    if !(1..=64).contains(&name.chars().count()) {
        return Err(AppError::field("name", "name must be 1–64 characters"));
    }
    Ok(name.to_owned())
}

fn check_color(color: Option<&str>) -> AppResult<Option<String>> {
    match color.map(str::trim).filter(|c| !c.is_empty()) {
        None => Ok(None),
        Some(c)
            if c.len() == 7
                && c.starts_with('#')
                && c[1..].chars().all(|x| x.is_ascii_hexdigit()) =>
        {
            Ok(Some(c.to_ascii_lowercase()))
        }
        Some(_) => Err(AppError::field("avatar_color", "color must be #rrggbb")),
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateProfile {
    pub name: String,
    pub avatar_color: Option<String>,
    pub restriction: Option<RestrictionDto>,
}

/// New account profile (main user only). A profile has its own history, lists and settings.
#[utoipa::path(
    post,
    path = "/profiles",
    operation_id = "create_profile",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateProfile,
    responses((status = 201, body = ProfileDto), (status = 403, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem))
)]
pub async fn create(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateProfile>,
) -> AppResult<(StatusCode, Json<ProfileDto>)> {
    let owner = require_owner(&state, &auth).await?;
    let name = check_name(&req.name)?;
    let color = check_color(req.avatar_color.as_deref())?;
    let restriction = req.restriction.map(RestrictionDto::validate).transpose()?;
    let existing = db::of_account(state.db(), owner.id).await?;
    if existing.len() > MAX_PROFILES {
        return Err(AppError::Conflict(format!(
            "an account can have at most {MAX_PROFILES} profiles"
        )));
    }
    // a manager's profile does not have their rights; otherwise it inherits the account's role (and its library restrictions)
    let role = if auth.role.as_ref() == ADMIN_ROLE || auth.is_admin() {
        USER_ROLE
    } else {
        auth.role.as_ref()
    };
    let id = Uuid::now_v7();
    // the profile's login name is only for uniqueness (the profile does not sign in with it)
    let suffix = id.simple().to_string();
    let username: String = format!(
        "{}~{}",
        owner.username.chars().take(40).collect::<String>(),
        &suffix[suffix.len() - 12..]
    );
    let mut tx = state.db().begin().await?;
    db::insert(
        &mut *tx,
        &NewProfile {
            id,
            owner_id: owner.id,
            username: &username,
            display_name: &name,
            avatar_color: color.as_deref(),
            role,
            now: OffsetDateTime::now_utc(),
        },
    )
    .await?;
    if let Some(r) = &restriction {
        db::set_restriction(&mut *tx, id, r).await?;
    }
    tx.commit().await?;
    let profile = account_profile(&state, owner.id, id).await?;
    Ok((StatusCode::CREATED, Json(profile.into())))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateProfile {
    pub name: Option<String>,
    /// `""` = default color.
    pub avatar_color: Option<String>,
    /// Restrictions (cannot be set for the main user).
    pub restriction: Option<RestrictionDto>,
}

/// Account profile edit (main user only).
#[utoipa::path(
    put,
    path = "/profiles/{id}",
    operation_id = "update_profile",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateProfile,
    responses((status = 200, body = ProfileDto), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn update(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateProfile>,
) -> AppResult<Json<ProfileDto>> {
    let owner = require_owner(&state, &auth).await?;
    let profile = account_profile(&state, owner.id, id).await?;
    let name = match req.name.as_deref() {
        Some(n) => Some(check_name(n)?),
        None => profile.display_name.clone(),
    };
    let color = match req.avatar_color.as_deref() {
        Some(c) => check_color(Some(c))?,
        None => profile.avatar_color.clone(),
    };
    let restriction = match req.restriction {
        Some(_) if profile.owner_id.is_none() => {
            return Err(AppError::field(
                "restriction",
                "the account owner cannot be restricted",
            ));
        }
        Some(r) => Some(r.validate()?),
        None => None,
    };
    let mut tx = state.db().begin().await?;
    db::set_appearance(&mut *tx, id, name.as_deref(), color.as_deref()).await?;
    if let Some(r) = &restriction {
        db::set_restriction(&mut *tx, id, r).await?;
    }
    tx.commit().await?;
    crate::services::profiles::invalidate(id);
    Ok(Json(account_profile(&state, owner.id, id).await?.into()))
}

/// Deletes a profile including its history and lists (main user only, not oneself).
#[utoipa::path(
    delete,
    path = "/profiles/{id}",
    operation_id = "delete_profile",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn delete(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    let owner = require_owner(&state, &auth).await?;
    let profile = account_profile(&state, owner.id, id).await?;
    if profile.owner_id.is_none() {
        return Err(AppError::Conflict(
            "the account owner cannot be deleted here".into(),
        ));
    }
    users::delete(state.db(), id).await?;
    state.roles().invalidate_user(id);
    avatars::remove(&state, profile.avatar_image.as_deref()).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Profile picture upload (request body = JPEG, PNG, WebP…; main user only, #63). The image is cropped
/// to a square; it replaces the color circle on every device.
#[utoipa::path(
    put,
    path = "/profiles/{id}/avatar",
    operation_id = "set_profile_avatar",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body(content = Vec<u8>, content_type = "image/*"),
    responses((status = 200, body = ProfileDto), (status = 403, body = Problem), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_avatar(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> AppResult<Json<ProfileDto>> {
    let owner = require_owner(&state, &auth).await?;
    let profile = account_profile(&state, owner.id, id).await?;
    let token = avatars::store(&state, &body).await?;
    db::set_avatar_image(state.db(), id, Some(&token)).await?;
    avatars::remove(&state, profile.avatar_image.as_deref()).await;
    Ok(Json(account_profile(&state, owner.id, id).await?.into()))
}

/// Removes the profile picture (back to the color circle; main user only).
#[utoipa::path(
    delete,
    path = "/profiles/{id}/avatar",
    operation_id = "delete_profile_avatar",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = ProfileDto), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn delete_avatar(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ProfileDto>> {
    let owner = require_owner(&state, &auth).await?;
    let profile = account_profile(&state, owner.id, id).await?;
    db::set_avatar_image(state.db(), id, None).await?;
    avatars::remove(&state, profile.avatar_image.as_deref()).await;
    Ok(Json(account_profile(&state, owner.id, id).await?.into()))
}

/// Profile picture (WebP). Public: the random token in the address is the access, a new picture gets
/// a new address, so it is cached forever.
#[utoipa::path(
    get,
    path = "/avatars/{token}",
    operation_id = "profile_avatar",
    tag = TAG,
    params(("token" = String, Path)),
    responses((status = 200, description = "Image (WebP)"), (status = 404, body = Problem))
)]
pub async fn avatar(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> AppResult<Response> {
    let path = avatars::path(&state, &token).ok_or(AppError::NotFound)?;
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    Ok((
        [
            (header::CONTENT_TYPE, "image/webp"),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response())
}

/// Switches a device to another account profile: the device moves to the profile and receives its tokens
/// (the device's old tokens stop being valid).
#[utoipa::path(
    post,
    path = "/profiles/{id}/switch",
    operation_id = "switch_profile",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = TokenResponse), (status = 404, body = Problem))
)]
pub async fn switch(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<TokenResponse>> {
    let me = svc::profile(&state, auth.user_id).await?;
    let target = account_profile(&state, me.account_id(), id).await?;
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    let user = users::get(&mut *tx, target.id)
        .await?
        .filter(|u| !u.disabled)
        .ok_or(AppError::NotFound)?;
    devices::delete_device_tokens(&mut *tx, auth.device_id).await?;
    devices::set_user(&mut *tx, auth.device_id, user.id).await?;
    let tokens = issue_tokens(&state, &mut tx, user, auth.device_id, now).await?;
    tx.commit().await?;
    tracing::info!(from = %auth.user_id, to = %id, device_id = %auth.device_id, "profile switch");
    Ok(Json(tokens))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetPin {
    /// New PIN (4–8 digits), `null` = remove the PIN.
    pub pin: Option<String>,
    /// Account password (confirmation).
    pub password: String,
}

/// Sets or removes the account PIN (main user only, with the password).
#[utoipa::path(
    put,
    path = "/profiles/pin",
    operation_id = "set_profile_pin",
    tag = TAG,
    security(("bearer" = [])),
    request_body = SetPin,
    responses((status = 204), (status = 403, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_pin(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<SetPin>,
) -> AppResult<StatusCode> {
    let owner = require_owner(&state, &auth).await?;
    if let Some(pin) = req.pin.as_deref() {
        svc::validate_pin(pin).map_err(|m| AppError::field("pin", m))?;
    }
    let user = users::get(state.db(), owner.id)
        .await?
        .ok_or(AppError::NotFound)?;
    let password = req.password;
    let valid =
        tokio::task::spawn_blocking(move || verify_password(&password, &user.password_hash))
            .await
            .map_err(AppError::internal)?;
    if !valid {
        return Err(AppError::field("password", "wrong password"));
    }
    let hash = match req.pin {
        Some(pin) => Some(svc::hash_pin(pin).await?),
        None => None,
    };
    db::set_pin_hash(state.db(), owner.id, hash.as_deref()).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UnlockRequest {
    /// Item (movie, series, season or episode); the whole title is unlocked.
    pub item_id: Uuid,
    pub pin: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UnlockDto {
    /// Until when the title is unlocked.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub until: OffsetDateTime,
}

/// Unlocks a locked title in a profile with the account PIN (for several hours).
#[utoipa::path(
    post,
    path = "/profiles/unlock",
    operation_id = "unlock_title",
    tag = TAG,
    security(("bearer" = [])),
    request_body = UnlockRequest,
    responses((status = 200, body = UnlockDto), (status = 404, body = Problem), (status = 409, body = Problem, description = "the account has no PIN"), (status = 422, body = Problem, description = "wrong PIN"), (status = 503, body = Problem, description = "too many wrong attempts"))
)]
pub async fn unlock(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<UnlockRequest>,
) -> AppResult<Json<UnlockDto>> {
    crate::routes::items::require_visible(&state, &auth, req.item_id).await?;
    let me = svc::profile(&state, auth.user_id).await?;
    svc::verify_pin(&state, me.account_id(), req.pin).await?;
    let until = svc::unlock(&state, auth.user_id, req.item_id).await?;
    Ok(Json(UnlockDto { until }))
}
