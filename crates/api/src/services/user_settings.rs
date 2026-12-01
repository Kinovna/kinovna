//! Per-user extension settings (linked accounts, e.g. tracking services): the description for the UI
//! from the schema, validation, encryption of secret values and a view for extensions (`UserSettings`).

use std::collections::{BTreeMap, HashMap};

use kinovna_db::user_settings as db;
use std::sync::Arc;

use kinovna_extensions::host::{AccountLink, AccountLinkStart, AccountStatus, UserSettings};
use kinovna_extensions::settings::SettingDef;
use kinovna_extensions::settings::group_schema;
use kinovna_extensions::{ExtError, ExtResult, UserSettingGroup, async_trait, with_timeout};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult, FieldError};
use crate::routes::admin_settings::SettingsGroup;
use crate::services::checks::{CheckItem, CheckReport};
use crate::state::AppState;

/// Verification may call a remote service.
const CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

fn group(state: &AppState, id: &str) -> AppResult<UserSettingGroup> {
    state
        .extensions()
        .user_settings()
        .into_iter()
        .find(|g| g.group.id == id)
        .ok_or(AppError::NotFound)
}

fn def<'a>(group: &'a UserSettingGroup, key: &str) -> Option<&'a SettingDef> {
    group.defs.iter().find(|d| d.key == key)
}

/// Group values for a user (secrets decrypted, missing = default).
async fn values(
    state: &AppState,
    user_id: Uuid,
    group: &UserSettingGroup,
) -> AppResult<HashMap<String, Value>> {
    let keyring = state.secrets().current().keyring().clone();
    let stored: HashMap<String, Value> =
        db::of_user(state.db(), user_id, &format!("{}.", group.group.id))
            .await?
            .into_iter()
            .collect();
    let mut out = HashMap::new();
    for d in &group.defs {
        let value = match stored.get(d.key) {
            Some(v) if d.secret => match v.as_str().map(|c| keyring.decrypt_str(c)) {
                Some(Ok(plain)) => Value::String(plain),
                _ => {
                    tracing::error!(key = d.key, "cannot decrypt user setting");
                    Value::String(String::new())
                }
            },
            Some(v) => v.clone(),
            None => d.default.clone(),
        };
        out.insert(d.key.to_owned(), value);
    }
    Ok(out)
}

/// Groups for the profile form (secret values only as "set").
pub async fn describe(state: &AppState, user_id: Uuid) -> AppResult<Vec<SettingsGroup>> {
    let mut out = Vec::new();
    for g in state.extensions().user_settings() {
        let current = values(state, user_id, &g).await?;
        let stored: Vec<String> = db::of_user(state.db(), user_id, &format!("{}.", g.group.id))
            .await?
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        let mut values = BTreeMap::new();
        let mut secrets = BTreeMap::new();
        for d in &g.defs {
            let v = current.get(d.key).cloned().unwrap_or(Value::Null);
            if d.secret {
                secrets.insert(d.key.to_owned(), v.as_str().is_some_and(|s| !s.is_empty()));
            } else {
                values.insert(d.key.to_owned(), v);
            }
        }
        out.push(SettingsGroup {
            id: g.group.id.to_owned(),
            title: g.group.title.to_owned(),
            description: g.group.description.to_owned(),
            schema: group_schema(&g.group, g.defs.iter()).0,
            values,
            customized: stored,
            secrets,
            testable: g.check.is_some(),
            account_link: g.account.is_some(),
        });
    }
    out.sort_by_key(|g| {
        state
            .extensions()
            .user_settings()
            .iter()
            .find(|u| u.group.id == g.id)
            .map_or(0, |u| u.group.order)
    });
    Ok(out)
}

/// Validates group changes. `null` or an empty secret string = deletion (return to default).
fn validate(
    group: &UserSettingGroup,
    changes: &BTreeMap<String, Value>,
) -> AppResult<Vec<(&'static str, Option<Value>)>> {
    let mut errors = Vec::new();
    let mut out = Vec::new();
    for (key, value) in changes {
        let Some(d) = def(group, key) else {
            errors.push(FieldError {
                field: key.clone(),
                message: "unknown setting".into(),
            });
            continue;
        };
        let clear = value.is_null() || (d.secret && value.as_str() == Some(""));
        if clear {
            out.push((d.key, None));
            continue;
        }
        match d.validate(value) {
            Ok(v) => out.push((d.key, Some(v))),
            Err(e) => errors.push(FieldError {
                field: key.clone(),
                message: e.message,
            }),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(AppError::Validation(errors))
    }
}

/// Saves a user's group changes.
pub async fn update(
    state: &AppState,
    user_id: Uuid,
    group_id: &str,
    changes: &BTreeMap<String, Value>,
) -> AppResult<()> {
    let g = &group(state, group_id)?;
    let keyring = state.secrets().current().keyring().clone();
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    for (key, value) in validate(g, changes)? {
        let secret = def(g, key).is_some_and(|d| d.secret);
        match value {
            None => db::delete(&mut *tx, user_id, key).await?,
            Some(v) => {
                let stored = if secret {
                    Value::String(keyring.encrypt_str(v.as_str().unwrap_or_default()))
                } else {
                    v
                };
                db::upsert(&mut *tx, user_id, key, &stored, now).await?;
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

/// Disconnecting: deletes all of the user's group values.
pub async fn clear(state: &AppState, user_id: Uuid, group_id: &str) -> AppResult<()> {
    let g = &group(state, group_id)?;
    if let Some(account) = &g.account
        && let Err(err) = with_timeout(CHECK_TIMEOUT, account.disconnect(user_id)).await
    {
        tracing::warn!(group = group_id, error = %err, "account disconnect failed");
    }
    for d in &g.defs {
        db::delete(state.db(), user_id, d.key).await?;
    }
    Ok(())
}

/// Group verification (stored values + unsaved changes from the form).
pub async fn check(
    state: &AppState,
    user_id: Uuid,
    group_id: &str,
    changes: &BTreeMap<String, Value>,
) -> AppResult<CheckReport> {
    let g = &group(state, group_id)?;
    let checker = g.check.as_ref().ok_or(AppError::NotFound)?;
    let mut current = values(state, user_id, g).await?;
    for (key, value) in validate(g, changes)? {
        let d = def(g, key).expect("validated key");
        current.insert(key.to_owned(), value.unwrap_or_else(|| d.default.clone()));
    }
    let item = match with_timeout(CHECK_TIMEOUT, checker.check(user_id, &current)).await {
        Ok(message) => CheckItem {
            name: g.group.title.to_owned(),
            ok: true,
            message,
        },
        Err(err) => CheckItem {
            name: g.group.title.to_owned(),
            ok: false,
            message: err.to_string(),
        },
    };
    Ok(CheckReport::from_items(vec![item]))
}

fn account(state: &AppState, group_id: &str) -> AppResult<Arc<dyn AccountLink>> {
    group(state, group_id)?
        .account
        .clone()
        .ok_or(AppError::NotFound)
}

fn link_error(err: ExtError) -> AppError {
    match err {
        ExtError::NotFound => AppError::NotFound,
        ExtError::NotConfigured(m) | ExtError::Unavailable(m) => AppError::Unavailable(m),
        other => AppError::Conflict(other.to_string()),
    }
}

/// State of a user's account link with a service.
pub async fn account_status(
    state: &AppState,
    user_id: Uuid,
    group_id: &str,
) -> AppResult<AccountStatus> {
    with_timeout(CHECK_TIMEOUT, account(state, group_id)?.status(user_id))
        .await
        .map_err(link_error)
}

/// Start of account linking (a code the user enters at the service).
pub async fn account_start(
    state: &AppState,
    user_id: Uuid,
    group_id: &str,
) -> AppResult<AccountLinkStart> {
    with_timeout(CHECK_TIMEOUT, account(state, group_id)?.start(user_id))
        .await
        .map_err(link_error)
}

/// Linking result (the client polls while `pending`).
pub async fn account_poll(
    state: &AppState,
    user_id: Uuid,
    group_id: &str,
) -> AppResult<AccountStatus> {
    with_timeout(CHECK_TIMEOUT, account(state, group_id)?.poll(user_id))
        .await
        .map_err(link_error)
}

/// Keys of secret settings of all extensions (re-encryption on AES rotation).
pub fn secret_keys(state: &AppState) -> Vec<&'static str> {
    state
        .extensions()
        .user_settings()
        .iter()
        .flat_map(|g| g.defs.iter())
        .filter(|d| d.secret)
        .map(|d| d.key)
        .collect()
}

/// View for extensions.
pub struct HostUserSettings(pub AppState);

fn ext(err: impl std::fmt::Display) -> ExtError {
    ExtError::Other(err.to_string())
}

#[async_trait]
impl UserSettings for HostUserSettings {
    async fn get(&self, user_id: Uuid, key: &str) -> ExtResult<Option<Value>> {
        let state = &self.0;
        let Some(g) = state
            .extensions()
            .user_settings()
            .into_iter()
            .find(|g| g.defs.iter().any(|d| d.key == key))
        else {
            return Ok(None);
        };
        let values = values(state, user_id, &g).await.map_err(ext)?;
        Ok(values.get(key).cloned())
    }

    async fn users_with(&self, key: &str) -> ExtResult<Vec<Uuid>> {
        db::users_with(self.0.db(), key).await.map_err(ext)
    }
}
