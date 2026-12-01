//! First-run wizard (server spec 5.2.4). Available only while there is no
//! user in the DB. Everything is saved atomically by a single `POST /setup`.

use std::path::PathBuf;

use axum::Json;
use axum::extract::{Path, State};
use kinovna_db::roots::{self, NewRoot};
use kinovna_db::users;
use kinovna_domain::auth::Role;
use kinovna_domain::paths::validate_root_dir;
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::dto::{DeviceInfo, TokenResponse};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::admin_users::{check_username, hash_new_password};
use crate::services::checks::{self, CheckReport};
use crate::services::sessions::{Origin, create_device, issue_tokens};
use crate::services::settings::{Changes, apply_in_tx};
use crate::state::AppState;

pub const TAG: &str = "setup";

fn already_done() -> AppError {
    AppError::Conflict("server is already set up".into())
}

async fn ensure_needs_setup(state: &AppState) -> AppResult<()> {
    if users::count(state.db()).await? > 0 {
        return Err(already_done());
    }
    Ok(())
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SetupStatus {
    /// `true`: the web should show the wizard instead of sign-in.
    pub needs_setup: bool,
    pub server_name: String,
    /// Default interface language (sign-in, wizard).
    pub language: String,
    /// Image thumbnail widths accepted by `GET /images/{id}?w=` (ascending).
    pub image_widths: Vec<u32>,
}

/// Is the first-run wizard needed?
#[utoipa::path(get, path = "/setup", tag = TAG, responses((status = 200, body = SetupStatus)))]
pub async fn status(State(state): State<AppState>) -> AppResult<Json<SetupStatus>> {
    Ok(Json(SetupStatus {
        language: crate::services::i18n::default_language(&state),
        needs_setup: users::count(state.db()).await? == 0,
        server_name: state.settings().snapshot().str(keys::SERVER_NAME),
        image_widths: crate::services::images::widths(&state),
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetupAdmin {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetupRoot {
    pub name: String,
    /// Absolute path under `KINOVNA_MEDIA_BASE`.
    pub path: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SetupRequest {
    pub admin: SetupAdmin,
    /// Device the wizard runs from (sign-in is returned right away).
    pub device: DeviceInfo,
    pub server_name: String,
    pub public_url: Option<String>,
    pub tmdb_token: Option<String>,
    /// E.g. `cs-CZ`.
    pub metadata_language: Option<String>,
    /// First storage root (optional).
    pub root: Option<SetupRoot>,
}

impl SetupRequest {
    fn setting_changes(&self) -> Changes {
        let mut changes = Changes::new();
        changes.insert(
            keys::SERVER_NAME.into(),
            Some(Value::String(self.server_name.clone())),
        );
        let optional = [
            (keys::PUBLIC_URL, &self.public_url),
            (keys::TMDB_TOKEN, &self.tmdb_token),
            (keys::TMDB_LANGUAGE, &self.metadata_language),
        ];
        for (key, value) in optional {
            if let Some(v) = value.as_deref().filter(|v| !v.trim().is_empty()) {
                changes.insert(key.into(), Some(Value::String(v.to_owned())));
            }
        }
        changes
    }
}

fn validate_root(state: &AppState, root: &SetupRoot) -> AppResult<(String, PathBuf)> {
    let name = root.name.trim().to_owned();
    if !(1..=128).contains(&name.chars().count()) {
        return Err(AppError::field(
            "root.name",
            "name must be 1–128 characters",
        ));
    }
    let path = validate_root_dir(
        &state.config().media_base,
        std::path::Path::new(root.path.trim()),
    )
    .map_err(|e| AppError::field("root.path", e.to_string()))?;
    Ok((name, path))
}

/// Completes the wizard: admin account, basic settings and optionally the first storage root.
/// After the first user is created the endpoint returns 409.
#[utoipa::path(
    post,
    path = "/setup",
    tag = TAG,
    request_body = SetupRequest,
    responses(
        (status = 200, body = TokenResponse, description = "Done; the admin is signed in"),
        (status = 409, body = Problem, description = "Server is already set up"),
        (status = 422, body = Problem),
    )
)]
pub async fn setup(
    State(state): State<AppState>,
    Json(req): Json<SetupRequest>,
) -> AppResult<Json<TokenResponse>> {
    ensure_needs_setup(&state).await?;
    let username = req.admin.username.trim().to_owned();
    check_username(&username)?;
    req.device.validate("device")?;
    let changes = state.settings().validate(&req.setting_changes())?;
    let root = req
        .root
        .as_ref()
        .map(|r| validate_root(&state, r))
        .transpose()?;
    let hash = hash_new_password(req.admin.password.clone()).await?;

    let now = OffsetDateTime::now_utc();
    let user_id = Uuid::now_v7();
    let keyring = state.secrets().current().keyring().clone();
    let mut tx = state.db().begin().await?;
    // Lock on the users table range: a concurrent second wizard waits and then ends with 409.
    if users::count_for_update(&mut *tx).await? > 0 {
        return Err(already_done());
    }
    users::insert(
        &mut *tx,
        user_id,
        &username,
        &hash,
        Role::Admin.as_str(),
        now,
    )
    .await?;
    let snapshot = state.settings().snapshot();
    let changed = apply_in_tx(
        &mut tx,
        &state.settings().registry(),
        &keyring,
        &snapshot,
        &changes,
        Some(user_id),
    )
    .await?;
    if let Some((name, path)) = &root {
        let mount_path = path.to_string_lossy();
        roots::insert(
            &mut *tx,
            &NewRoot {
                id: Uuid::now_v7(),
                name,
                mount_path: &mount_path,
                writable: false,
                scan_enabled: false,
                watch_enabled: false,
                excluded_paths: &[],
                now,
            },
        )
        .await?;
    }
    let device_id = create_device(&mut tx, user_id, &req.device, Origin::Setup, now).await?;
    let user = users::get(&mut *tx, user_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let tokens = issue_tokens(&state, &mut tx, user, device_id, now).await?;
    tx.commit().await?;

    state.settings().reload(state.db(), &keyring).await?;
    state.events().publish(
        Some(user_id),
        EventPayload::UserCreated {
            created_user_id: user_id,
        },
    );
    if !changed.is_empty() {
        state.events().publish(
            Some(user_id),
            EventPayload::SettingsChanged { keys: changed },
        );
    }
    tracing::info!(%user_id, "initial setup completed");
    Ok(Json(tokens))
}

/// Verifies settings in the wizard (e.g. TMDB token) without saving. Only before the wizard is completed.
#[utoipa::path(
    post,
    path = "/setup/test/{group}",
    tag = TAG,
    params(("group" = String, Path, description = "`general`, `metadata` or `media`")),
    request_body = crate::routes::admin_settings::UpdateSettings,
    responses((status = 200, body = CheckReport), (status = 409, body = Problem), (status = 422, body = Problem))
)]
pub async fn test(
    State(state): State<AppState>,
    Path(group): Path<String>,
    Json(req): Json<crate::routes::admin_settings::UpdateSettings>,
) -> AppResult<Json<CheckReport>> {
    ensure_needs_setup(&state).await?;
    let changes: Changes = req.values.into_iter().map(|(k, v)| (k, Some(v))).collect();
    let snapshot = state.settings().preview(&changes)?;
    Ok(Json(checks::run(&state, &group, &snapshot).await?))
}
