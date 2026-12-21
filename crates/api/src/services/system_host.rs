//! Server administration for plugins (`host.system.*`): the admin API handlers called on behalf
//! of a user, with that user's own permissions (a plugin never gets more than the user has).

use axum::Json;
use axum::extract::{Path, Query, State};
use kinovna_extensions::system::{SystemHost, ops};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::{AuthUser, perm};
use crate::error::AppError;
use crate::routes::{admin_jobs, admin_plugins, admin_settings, admin_system, admin_tasks};
use crate::state::AppState;

/// Most log records one call returns.
const LOGS_MAX: usize = 2000;

pub struct HostSystem(pub AppState);

fn ext(err: AppError) -> ExtError {
    match err {
        AppError::NotFound => ExtError::NotFound,
        AppError::Forbidden => {
            ExtError::Unauthorized("the user lacks the permission for this operation".into())
        }
        AppError::BadRequest(m) | AppError::Conflict(m) => ExtError::Invalid(m),
        other => ExtError::Other(other.to_string()),
    }
}

fn params<T: DeserializeOwned>(value: Value) -> ExtResult<T> {
    let value = if value.is_null() { json!({}) } else { value };
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid params: {e}")))
}

fn id<T: DeserializeOwned>(value: &Value) -> ExtResult<T> {
    serde_json::from_value(value.get("id").cloned().unwrap_or(Value::Null))
        .map_err(|e| ExtError::Invalid(format!("invalid id: {e}")))
}

fn out<T: serde::Serialize>(value: T) -> ExtResult<Value> {
    serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))
}

/// Filter of log records (`level` = minimum, `plugin`, `contains` = text anywhere in the record).
#[derive(Debug, Default, serde::Deserialize)]
struct LogsFilter {
    limit: Option<usize>,
    level: Option<String>,
    plugin: Option<String>,
    contains: Option<String>,
}

fn level_rank(level: &str) -> u8 {
    match level.to_ascii_lowercase().as_str() {
        "error" => 4,
        "warn" | "warning" => 3,
        "info" => 2,
        "debug" => 1,
        _ => 0,
    }
}

fn filter_logs(records: Vec<Value>, f: &LogsFilter) -> Vec<Value> {
    let min = f.level.as_deref().map(level_rank).unwrap_or(0);
    let needle = f.contains.as_deref().map(str::to_lowercase);
    let limit = f.limit.unwrap_or(200).clamp(1, LOGS_MAX);
    records
        .into_iter()
        .filter(|r| {
            let level = r.get("level").and_then(Value::as_str).unwrap_or("info");
            level_rank(level) >= min
        })
        .filter(|r| {
            f.plugin
                .as_deref()
                .is_none_or(|p| r.pointer("/fields/plugin").and_then(Value::as_str) == Some(p))
        })
        .filter(|r| {
            needle
                .as_deref()
                .is_none_or(|n| r.to_string().to_lowercase().contains(n))
        })
        .take(limit)
        .collect()
}

#[async_trait]
impl SystemHost for HostSystem {
    async fn call(&self, user_id: Uuid, op: &str, p: Value) -> ExtResult<Value> {
        let state = self.0.clone();
        let user = AuthUser::load(&state, user_id, Uuid::nil())
            .await
            .map_err(ext)?
            .ok_or(ExtError::NotFound)?;
        let st = || State(state.clone());
        match op {
            ops::LOGS => {
                let filter: LogsFilter = params(p)?;
                // permission check through the handler itself, then filtering of all records
                let Json(all) = admin_system::logs(
                    st(),
                    user.allowed::<perm::SystemLogs>().map_err(ext)?,
                    Query(params(json!({ "limit": LOGS_MAX }))?),
                )
                .await;
                out(filter_logs(all, &filter))
            }
            ops::INFO => {
                let Json(v) =
                    admin_system::info(st(), user.allowed::<perm::SystemInfo>().map_err(ext)?)
                        .await;
                out(v)
            }
            ops::OVERVIEW => {
                let Json(v) =
                    admin_system::overview(st(), user.allowed::<perm::Overview>().map_err(ext)?)
                        .await
                        .map_err(ext)?;
                out(v)
            }
            ops::ATTENTION => {
                let Json(v) = admin_system::attention(
                    st(),
                    user.allowed::<perm::Attention>().map_err(ext)?,
                    Query(params(p)?),
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            ops::TASKS => {
                let Json(v) =
                    admin_tasks::list_tasks(st(), user.allowed::<perm::TasksView>().map_err(ext)?)
                        .await
                        .map_err(ext)?;
                out(v)
            }
            ops::TASK_HISTORY => {
                let Json(v) = admin_tasks::task_history(
                    st(),
                    user.allowed::<perm::TasksView>().map_err(ext)?,
                    Path(id(&p)?),
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            ops::JOBS => {
                let Json(v) = admin_jobs::list_jobs(
                    st(),
                    user.allowed::<perm::TasksView>().map_err(ext)?,
                    Query(params(p)?),
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            ops::PLUGINS => {
                let Json(v) = admin_plugins::list_plugins(
                    st(),
                    user.allowed::<perm::PluginsAny>().map_err(ext)?,
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            ops::SETTINGS => {
                let Json(v) = admin_settings::get_settings(
                    st(),
                    user.allowed::<perm::SettingsOrPlugins>().map_err(ext)?,
                )
                .await;
                out(v)
            }
            ops::SETTINGS_AUDIT => {
                let Json(v) = admin_settings::audit(
                    st(),
                    user.allowed::<perm::Settings>().map_err(ext)?,
                    Query(params(p)?),
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            ops::TASK_RUN => {
                let (_, Json(v)) = admin_tasks::run_task(
                    st(),
                    user.allowed::<perm::TasksRun>().map_err(ext)?,
                    Path(id(&p)?),
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            ops::JOB_RETRY => {
                admin_jobs::retry_job(
                    st(),
                    user.allowed::<perm::TasksRun>().map_err(ext)?,
                    Path(id(&p)?),
                )
                .await
                .map_err(ext)?;
                Ok(Value::Null)
            }
            ops::JOB_CANCEL => {
                admin_jobs::cancel_job(
                    st(),
                    user.allowed::<perm::TasksRun>().map_err(ext)?,
                    Path(id(&p)?),
                )
                .await
                .map_err(ext)?;
                Ok(Value::Null)
            }
            ops::PLUGIN_RESTART => {
                let Json(v) = admin_plugins::restart_plugin(
                    st(),
                    user.allowed::<perm::PluginsConfigure>().map_err(ext)?,
                    Path(id(&p)?),
                )
                .await
                .map_err(ext)?;
                out(v)
            }
            other => Err(ExtError::Unsupported(format!("unknown operation {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(level: &str, plugin: Option<&str>, msg: &str) -> Value {
        let mut fields = json!({ "message": msg });
        if let Some(p) = plugin {
            fields["plugin"] = json!(p);
        }
        json!({ "level": level, "fields": fields })
    }

    #[test]
    fn logs_filter_by_level_plugin_and_text() {
        let all = vec![
            rec("ERROR", Some("torrent"), "tracker timeout"),
            rec("INFO", None, "scan finished"),
            rec("WARN", Some("torrent"), "slow peer"),
            rec("DEBUG", Some("csfd"), "fetch"),
        ];
        let f = |level: Option<&str>, plugin: Option<&str>, contains: Option<&str>| LogsFilter {
            limit: None,
            level: level.map(Into::into),
            plugin: plugin.map(Into::into),
            contains: contains.map(Into::into),
        };
        assert_eq!(
            filter_logs(all.clone(), &f(Some("warn"), None, None)).len(),
            2
        );
        assert_eq!(
            filter_logs(all.clone(), &f(None, Some("torrent"), None)).len(),
            2
        );
        assert_eq!(
            filter_logs(all.clone(), &f(None, None, Some("SCAN"))).len(),
            1
        );
        assert_eq!(
            filter_logs(all, &f(Some("error"), Some("csfd"), None)).len(),
            0
        );
    }
}
