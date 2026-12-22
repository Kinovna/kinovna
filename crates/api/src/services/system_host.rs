//! Server administration for plugins (`host.system.*`): the admin API handlers called on behalf
//! of a user, with that user's own permissions (a plugin never gets more than the user has).

use std::sync::OnceLock;

use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{Method, Request, Uri, header};
use axum::{Json, Router};
use kinovna_extensions::system::{SystemHost, ops};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::auth::{ActingAs, AuthUser, perm};
use crate::error::AppError;
use crate::routes::{admin_jobs, admin_plugins, admin_settings, admin_system, admin_tasks};
use crate::services::impact;
use crate::state::AppState;

/// Most log records one call returns.
const LOGS_MAX: usize = 2000;
/// Largest API response body read for a plugin.
const API_BODY_MAX: usize = 4 * 1024 * 1024;

pub struct HostSystem {
    state: AppState,
    /// The server router for API calls on behalf of a user (built on first use).
    router: OnceLock<Router>,
}

impl HostSystem {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            router: OnceLock::new(),
        }
    }

    /// Calls the REST API in-process as `user`: the same handlers, permissions and request log
    /// as a call from the apps.
    async fn api(&self, user: Uuid, op: &str, p: Value) -> ExtResult<Value> {
        #[derive(serde::Deserialize)]
        struct Call {
            #[serde(default)]
            method: Option<String>,
            path: String,
            #[serde(default)]
            body: Option<Value>,
        }
        let call: Call = params(p)?;
        let method = match (op, call.method.as_deref()) {
            (ops::API_GET, None | Some("GET" | "get")) => Method::GET,
            (ops::API_GET, Some(_)) => {
                return Err(ExtError::Invalid("api_get only reads (GET)".into()));
            }
            (_, m) => Method::from_bytes(m.unwrap_or("POST").to_ascii_uppercase().as_bytes())
                .map_err(|_| ExtError::Invalid("invalid method".into()))?,
        };
        let uri: Uri = call
            .path
            .trim()
            .parse()
            .map_err(|_| ExtError::Invalid("invalid path".into()))?;
        let impact =
            impact::of_request(&self.state, user, &method, &uri, call.body.as_ref()).await?;
        if op == ops::API_IMPACT {
            return out(impact);
        }
        if impact.deletes > impact::DELETE_MAX {
            return Err(ExtError::Invalid(format!(
                "the request would delete {} things; at most {} are allowed",
                impact.deletes,
                impact::DELETE_MAX
            )));
        }
        let body = match &call.body {
            Some(b) if !b.is_null() => Body::from(b.to_string()),
            _ => Body::empty(),
        };
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .extension(ActingAs(user))
            .body(body)
            .map_err(|e| ExtError::Invalid(e.to_string()))?;
        let router = self
            .router
            .get_or_init(|| crate::router(self.state.clone()))
            .clone();
        let response = tower::ServiceExt::oneshot(router, request)
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?;
        let status = response.status().as_u16();
        let kind = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let bytes = axum::body::to_bytes(response.into_body(), API_BODY_MAX)
            .await
            .map_err(|_| ExtError::Other("response too large".into()))?;
        let body = if bytes.is_empty() {
            Value::Null
        } else if kind.contains("json") {
            serde_json::from_slice(&bytes)
                .unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)))
        } else if kind.starts_with("text/") {
            json!(String::from_utf8_lossy(&bytes))
        } else {
            json!({ "content_type": kind, "bytes": bytes.len() })
        };
        Ok(json!({ "status": status, "body": body }))
    }
}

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
        if [ops::API_GET, ops::API_IMPACT, ops::API].contains(&op) {
            return self.api(user_id, op, p).await;
        }
        let state = self.state.clone();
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
