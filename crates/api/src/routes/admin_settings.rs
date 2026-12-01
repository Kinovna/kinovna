//! Settings registry for the admin UI (server spec 5.2.2). Forms in the UI are generated
//! from each group's JSON schema. The API never returns secret values.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::devices;
use kinovna_db::settings as db_settings;
use kinovna_domain::permissions::keys;
use kinovna_domain::settings::Snapshot;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::settings::group_schema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, AuthUser, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::services::checks::{self, CheckReport, TESTABLE_GROUPS};
use crate::services::settings::Changes;
use crate::services::user_settings;
use crate::state::AppState;

pub const TAG: &str = "admin-settings";

#[derive(Debug, Serialize, ToSchema)]
pub struct SettingsGroup {
    pub id: String,
    pub title: String,
    pub description: String,
    /// JSON schema (draft 2020-12) for generating the form. Field order is in `x-order`.
    #[schema(value_type = HashMap<String, serde_json::Value>)]
    pub schema: Value,
    /// Current values (without secrets).
    #[schema(value_type = HashMap<String, serde_json::Value>)]
    pub values: BTreeMap<String, Value>,
    /// Keys that have a stored value (not the default).
    pub customized: Vec<String>,
    /// For secret keys only information whether they are set.
    pub secrets: BTreeMap<String, bool>,
    /// The group has a test (`POST /admin/settings/test/{group}`).
    pub testable: bool,
    /// The service is linked by signing in (`/me/integrations/{group}/account`), not by a token.
    #[serde(default)]
    pub account_link: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SettingsResponse {
    pub groups: Vec<SettingsGroup>,
}

pub fn describe(snapshot: &Snapshot) -> SettingsResponse {
    let registry = snapshot.registry();
    let groups = registry
        .groups()
        .iter()
        .map(|group| {
            let mut values = BTreeMap::new();
            let mut secrets = BTreeMap::new();
            let mut customized = Vec::new();
            for def in registry.defs_in(group.id) {
                if def.secret {
                    secrets.insert(def.key.to_owned(), !snapshot.str(def.key).is_empty());
                } else {
                    values.insert(def.key.to_owned(), snapshot.value(def.key));
                    if snapshot.is_stored(def.key) {
                        customized.push(def.key.to_owned());
                    }
                }
            }
            SettingsGroup {
                account_link: false,
                id: group.id.to_owned(),
                title: group.title.to_owned(),
                description: group.description.to_owned(),
                schema: group_schema(group, registry.defs_in(group.id)).0,
                values,
                customized,
                secrets,
                testable: TESTABLE_GROUPS.contains(&group.id),
            }
        })
        .collect();
    SettingsResponse { groups }
}

/// Settings registry: groups, schemas and current values.
#[utoipa::path(get, path = "/admin/settings", tag = TAG, security(("bearer" = [])), responses((status = 200, body = SettingsResponse), (status = 403, body = Problem)))]
pub async fn get_settings(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::SettingsOrPlugins>,
) -> Json<SettingsResponse> {
    Json(scoped(&admin, describe(&state.settings().snapshot())))
}

/// Plugin settings can also be changed by the plugin manager (`plugins.configure`), other settings only by
/// the server settings manager.
fn full_access(user: &AuthUser) -> bool {
    user.can(keys::SETTINGS_MANAGE)
}

/// Settings of individual plugins (`plugin.<id>.*`) and plugin catalogs (`plugins.*`).
fn plugin_scope(key: &str) -> bool {
    key.starts_with("plugin.") || key == "plugins" || key.starts_with("plugins.")
}

fn scoped(user: &AuthUser, mut res: SettingsResponse) -> SettingsResponse {
    if !full_access(user) {
        res.groups.retain(|g| plugin_scope(&g.id));
    }
    res
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct UpdateSettings {
    /// New values. For a secret key an empty string means delete.
    #[serde(default)]
    #[schema(value_type = HashMap<String, serde_json::Value>)]
    pub values: BTreeMap<String, Value>,
    /// Keys that return to the default value.
    #[serde(default)]
    pub reset: Vec<String>,
}

impl UpdateSettings {
    fn into_changes(self, state: &AppState) -> Changes {
        let registry = state.settings().registry();
        let mut changes: Changes = self
            .values
            .into_iter()
            .map(|(key, value)| {
                let clears_secret =
                    registry.get(&key).is_some_and(|d| d.secret) && value.as_str() == Some("");
                (key, (!clears_secret).then_some(value))
            })
            .collect();
        for key in self.reset {
            changes.insert(key, None);
        }
        changes
    }
}

/// Saves changes. Applies immediately without a restart (hot reload).
#[utoipa::path(
    put,
    path = "/admin/settings",
    tag = TAG,
    security(("bearer" = [])),
    request_body = UpdateSettings,
    responses((status = 200, body = SettingsResponse), (status = 422, body = Problem))
)]
pub async fn update_settings(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::SettingsOrPlugins>,
    Json(req): Json<UpdateSettings>,
) -> AppResult<Json<SettingsResponse>> {
    if !full_access(&admin)
        && !req
            .values
            .keys()
            .chain(req.reset.iter())
            .all(|k| plugin_scope(k))
    {
        return Err(AppError::Forbidden);
    }
    let changes = req.into_changes(&state);
    let keyring = state.secrets().current().keyring().clone();
    let changed = state
        .settings()
        .update(state.db(), &keyring, &changes, Some(admin.user_id))
        .await?;
    if !changed.is_empty() {
        tracing::info!(keys = ?changed, "settings changed");
        state.events().publish(
            Some(admin.user_id),
            EventPayload::SettingsChanged { keys: changed },
        );
    }
    Ok(Json(scoped(&admin, describe(&state.settings().snapshot()))))
}

/// Verifies a settings group. Optionally with unsaved values (the "Verify" button in the form).
#[utoipa::path(
    post,
    path = "/admin/settings/test/{group}",
    tag = TAG,
    security(("bearer" = [])),
    params(("group" = String, Path, description = "`general`, `metadata` or `media`")),
    request_body(content = Option<UpdateSettings>),
    responses((status = 200, body = CheckReport), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn test_settings(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::SettingsOrPlugins>,
    Path(group): Path<String>,
    body: Option<Json<UpdateSettings>>,
) -> AppResult<Json<CheckReport>> {
    if !full_access(&admin) && !plugin_scope(&group) {
        return Err(AppError::Forbidden);
    }
    let changes = body
        .map(|Json(b)| b.into_changes(&state))
        .unwrap_or_default();
    let snapshot = state.settings().preview(&changes)?;
    Ok(Json(checks::run(&state, &group, &snapshot).await?))
}

/// Key rotation. `jwt` signs out all devices, `hmac` invalidates signed links,
/// `aes` re-encrypts all stored secret values in a single transaction.
#[utoipa::path(
    post,
    path = "/admin/settings/rotate/{secret}",
    tag = TAG,
    security(("bearer" = [])),
    params(("secret" = String, Path, description = "`jwt`, `hmac` or `aes`")),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn rotate_secret(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::Settings>,
    Path(secret): Path<String>,
) -> AppResult<StatusCode> {
    let secrets = state.secrets();
    let _guard = secrets.lock_rotation().await;
    match secret.as_str() {
        "jwt" => {
            secrets.rotate_jwt().map_err(AppError::internal)?;
            devices::revoke_all_tokens(state.db(), OffsetDateTime::now_utc()).await?;
        }
        "hmac" => secrets.rotate_hmac().map_err(AppError::internal)?,
        "aes" => rotate_aes(&state).await?,
        _ => return Err(AppError::NotFound),
    }
    tracing::warn!(secret, user_id = %admin.user_id, "secret rotated");
    Ok(StatusCode::NO_CONTENT)
}

async fn rotate_aes(state: &AppState) -> AppResult<()> {
    let secrets = state.secrets();
    // 1. new active key; old ones stay in the file until everything is re-encrypted
    secrets.begin_aes_rotation().map_err(AppError::internal)?;
    let keyring = secrets.current().keyring().clone();
    let secret_keys: Vec<&str> = state
        .settings()
        .registry()
        .defs()
        .iter()
        .filter(|d| d.secret)
        .map(|d| d.key)
        .collect();

    let mut tx = state.db().begin().await?;
    let values = db_settings::load_encrypted(&mut tx, &secret_keys).await?;
    let count = values.len();
    for value in values {
        let plain = keyring
            .decrypt(value.ciphertext())
            .map_err(AppError::internal)?;
        let value = value.with_ciphertext(keyring.encrypt(&plain));
        db_settings::store_encrypted(&mut tx, &value).await?;
    }
    // secret per-user extension settings (tokens of linked accounts)
    let user_keys = user_settings::secret_keys(state);
    let user_values = kinovna_db::user_settings::all_with_keys(&mut *tx, &user_keys).await?;
    let count = count + user_values.len();
    let now = OffsetDateTime::now_utc();
    for (user_id, key, value) in user_values {
        let Some(cipher) = value.as_str() else {
            continue;
        };
        let plain = keyring.decrypt(cipher).map_err(AppError::internal)?;
        let value = serde_json::Value::String(keyring.encrypt(&plain));
        kinovna_db::user_settings::upsert(&mut *tx, user_id, &key, &value, now).await?;
    }
    tx.commit().await?;
    // 2. everything is encrypted with the new key, old keys can be discarded
    secrets.finish_aes_rotation().map_err(AppError::internal)?;
    tracing::info!(count, "AES key rotated, values re-encrypted");
    Ok(())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditQuery {
    /// Number of records (1–200, default 50).
    pub limit: Option<u32>,
    /// `next_cursor` from the previous page.
    pub cursor: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuditEntry {
    pub id: Uuid,
    pub key: String,
    /// `null` for secret keys and when returning to the default value.
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub old_value: Option<Value>,
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub new_value: Option<Value>,
    pub secret: bool,
    pub changed_by: Option<Uuid>,
    pub changed_by_name: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct AuditPage {
    pub items: Vec<AuditEntry>,
    pub next_cursor: Option<Uuid>,
}

/// Settings change history, newest first.
#[utoipa::path(
    get,
    path = "/admin/settings/audit",
    tag = TAG,
    security(("bearer" = [])),
    params(AuditQuery),
    responses((status = 200, body = AuditPage))
)]
pub async fn audit(
    State(state): State<AppState>,
    _admin: Allowed<perm::Settings>,
    Query(q): Query<AuditQuery>,
) -> AppResult<Json<AuditPage>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let registry = state.settings().registry();
    let rows = db_settings::list_audit(state.db(), q.cursor, limit).await?;
    let next_cursor = (rows.len() == limit as usize)
        .then(|| rows.last().map(|r| r.id))
        .flatten();
    let items = rows
        .into_iter()
        .map(|r| AuditEntry {
            secret: registry.get(&r.key).is_some_and(|d| d.secret),
            id: r.id,
            key: r.key,
            old_value: r.old_value.map(|j| j.0),
            new_value: r.new_value.map(|j| j.0),
            changed_by: r.changed_by,
            changed_by_name: r.changed_by_name,
            changed_at: r.changed_at,
        })
        .collect();
    Ok(Json(AuditPage { items, next_cursor }))
}
