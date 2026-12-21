//! Host API for plugin processes (`host.*`). Each plugin sees only its own settings
//! (`plugin.<id>.*`) and its own storage, the library only with a permission from its `initialize`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use kinovna_extensions::async_trait;
use kinovna_extensions::files::{FileTarget, FilesHost};
use kinovna_extensions::host::{KvStore, LibraryHost, SettingsView, UserSettings};
use kinovna_extensions::import::{ImportRequest, LibraryImport, UserDirectory};
use kinovna_extensions::lists::{ListSpec, ListsHost};
use kinovna_extensions::mirror::{LibraryMirror, MirrorRequest};
use kinovna_extensions::notify::{Notifier, Notify};
use kinovna_extensions::system::{SystemHost, ops as system_ops};
use kinovna_extensions::types::ItemKind;
use kinovna_plugin_sdk::protocol::{RpcError, codes, host as h, permissions};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::mpsc;
use uuid::Uuid;

use crate::process::host_error;

/// Maximum data from `host.files.read` (image or text preview).
pub const MAX_READ_BYTES: u64 = 25 * 1024 * 1024;
/// Maximum data to `host.files.write` (saving text from the editor).
pub const MAX_WRITE_BYTES: u64 = 10 * 1024 * 1024;

/// Handler of plugin requests to the server.
#[async_trait]
pub trait HostApi: Send + Sync {
    async fn handle(&self, plugin_id: &str, method: &str, params: Value)
    -> Result<Value, RpcError>;
}

/// Storage in the namespace of the given plugin.
pub type KvFactory = Arc<dyn Fn(&str) -> Arc<dyn KvStore> + Send + Sync>;

/// Core services the host API reads from.
#[derive(Clone)]
pub struct HostServices {
    pub settings: Arc<dyn SettingsView>,
    pub users: Arc<dyn UserSettings>,
    pub library: Arc<dyn LibraryHost>,
    pub lists: Arc<dyn ListsHost>,
    /// Files in storage roots.
    pub files: Arc<dyn FilesHost>,
    /// Import of titles and files into the library.
    pub import: Arc<dyn LibraryImport>,
    /// 1:1 copy of the library from another server.
    pub mirror: Arc<dyn LibraryMirror>,
    /// Kinovna users.
    pub directory: Arc<dyn UserDirectory>,
    /// Notifications to users.
    pub notifier: Arc<dyn Notifier>,
    /// Server administration on behalf of a user.
    pub system: Arc<dyn SystemHost>,
    /// Storage in the plugin namespace.
    pub kv: KvFactory,
}

/// Standard host API over core services.
pub struct StandardHost {
    services: HostServices,
    /// Plugin permissions according to their `initialize`.
    grants: RwLock<HashMap<String, Vec<String>>>,
    /// Progress of running jobs (`run_id` → channel to the reporter).
    progress: Mutex<HashMap<Uuid, mpsc::UnboundedSender<f64>>>,
}

impl StandardHost {
    pub fn new(services: HostServices) -> Arc<Self> {
        Arc::new(Self {
            services,
            grants: RwLock::default(),
            progress: Mutex::default(),
        })
    }

    pub fn grant(&self, plugin_id: &str, permissions: Vec<String>) {
        self.grants
            .write()
            .expect("grants")
            .insert(plugin_id.to_owned(), permissions);
    }

    pub fn revoke(&self, plugin_id: &str) {
        self.grants.write().expect("grants").remove(plugin_id);
    }

    /// Registers job progress reporting; it is cancelled by dropping the receiver.
    pub fn watch_progress(&self, run_id: Uuid) -> mpsc::UnboundedReceiver<f64> {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut map = self.progress.lock().expect("progress");
        map.retain(|_, tx| !tx.is_closed());
        map.insert(run_id, tx);
        rx
    }

    fn require(&self, plugin_id: &str, permission: &str) -> Result<(), RpcError> {
        let granted = self
            .grants
            .read()
            .expect("grants")
            .get(plugin_id)
            .is_some_and(|p| p.iter().any(|x| x == permission));
        if granted {
            Ok(())
        } else {
            Err(RpcError {
                code: codes::PERMISSION_DENIED,
                message: format!("plugin {plugin_id} lacks permission {permission}"),
                data: None,
            })
        }
    }
}

fn arg<T: DeserializeOwned>(params: &Value, name: &str) -> Result<T, RpcError> {
    serde_json::from_value(params.get(name).cloned().unwrap_or(Value::Null)).map_err(|e| RpcError {
        code: codes::INVALID_PARAMS,
        message: format!("invalid parameter {name}: {e}"),
        data: None,
    })
}

/// Optional time (RFC 3339) from a parameter; missing = `None`.
fn time_arg(params: &Value, name: &str) -> Result<Option<time::OffsetDateTime>, RpcError> {
    let Some(text) = arg::<Option<String>>(params, name)? else {
        return Ok(None);
    };
    time::OffsetDateTime::parse(&text, &time::format_description::well_known::Rfc3339)
        .map(Some)
        .map_err(|e| RpcError {
            code: codes::INVALID_PARAMS,
            message: format!("invalid parameter {name}: {e}"),
            data: None,
        })
}

/// The settings key must belong to the plugin.
/// Server settings that every plugin may read (core rules it should behave
/// the same way by), see `kinovna_domain::settings::keys`.
const PUBLIC_SETTINGS: &[&str] = &[
    "playback.resume_min_percent",
    "general.ui_language",
    "auth.access_grace_days",
];

fn own_key(plugin_id: &str, key: &str) -> Result<(), RpcError> {
    if key.starts_with(&format!("plugin.{plugin_id}.")) {
        Ok(())
    } else {
        Err(RpcError {
            code: codes::PERMISSION_DENIED,
            message: format!("plugin {plugin_id} may only read plugin.{plugin_id}.* settings"),
            data: None,
        })
    }
}

/// Specific plugin permission (`plugin.<id>.<key>`, without patterns).
fn own_permission(plugin_id: &str, permission: &str) -> bool {
    permission
        .strip_prefix(&format!("plugin.{plugin_id}."))
        .is_some_and(|key| !key.is_empty() && !key.contains('*'))
}

fn to_value<T: serde::Serialize>(v: T) -> Result<Value, RpcError> {
    Ok(serde_json::to_value(v).unwrap_or(Value::Null))
}

#[async_trait]
impl HostApi for StandardHost {
    async fn handle(
        &self,
        plugin_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, RpcError> {
        let s = &self.services;
        match method {
            h::LOG => {
                let level: String = arg(&params, "level").unwrap_or_else(|_| "info".into());
                let message: String = arg(&params, "message")?;
                match level.as_str() {
                    "error" => tracing::error!(plugin = plugin_id, "{message}"),
                    "warn" => tracing::warn!(plugin = plugin_id, "{message}"),
                    "debug" => tracing::debug!(plugin = plugin_id, "{message}"),
                    _ => tracing::info!(plugin = plugin_id, "{message}"),
                }
                Ok(Value::Null)
            }
            h::SETTING => {
                let key: String = arg(&params, "key")?;
                if !PUBLIC_SETTINGS.contains(&key.as_str()) {
                    own_key(plugin_id, &key)?;
                }
                to_value(s.settings.get(&key))
            }
            h::KV_GET => {
                let key: String = arg(&params, "key")?;
                (s.kv)(plugin_id)
                    .get(&key)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::KV_SET => {
                let key: String = arg(&params, "key")?;
                let value = params.get("value").cloned().unwrap_or(Value::Null);
                (s.kv)(plugin_id)
                    .set(&key, value)
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::KV_DELETE => {
                let key: String = arg(&params, "key")?;
                (s.kv)(plugin_id).delete(&key).await.map_err(host_error)?;
                Ok(Value::Null)
            }
            h::USER_SETTING => {
                let key: String = arg(&params, "key")?;
                own_key(plugin_id, &key)?;
                let user: Uuid = arg(&params, "user_id")?;
                s.users
                    .get(user, &key)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::USERS_WITH => {
                let key: String = arg(&params, "key")?;
                own_key(plugin_id, &key)?;
                s.users
                    .users_with(&key)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_ITEM => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let id: Uuid = arg(&params, "id")?;
                s.library
                    .item(id)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_FIND => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let kind: ItemKind = arg(&params, "kind")?;
                let provider: String = arg(&params, "provider")?;
                let id: String = arg(&params, "id")?;
                s.library
                    .find(kind, &provider, &id)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_EPISODE => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let series: Uuid = arg(&params, "series_id")?;
                let season: u16 = arg(&params, "season")?;
                let episode: u16 = arg(&params, "episode")?;
                s.library
                    .episode(series, season, episode)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_INDEX => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                s.library
                    .index()
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_WITHOUT_EXTERNAL_ID => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let provider: String = arg(&params, "provider")?;
                let after: Option<Uuid> = arg(&params, "after")?;
                let limit: u32 = arg(&params, "limit")?;
                s.library
                    .without_external_id(&provider, after, limit.clamp(1, 500))
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_WATCHED | h::LIBRARY_UNWATCHED | h::LIBRARY_IN_PROGRESS => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let user: Uuid = arg(&params, "user_id")?;
                let since: Option<String> = arg(&params, "since")?;
                let since = match since {
                    Some(s) => Some(OffsetDateTime::parse(&s, &Rfc3339).map_err(|e| RpcError {
                        code: codes::INVALID_PARAMS,
                        message: format!("invalid since: {e}"),
                        data: None,
                    })?),
                    None => None,
                };
                let items = match method {
                    h::LIBRARY_WATCHED => s.library.watched(user, since).await,
                    h::LIBRARY_UNWATCHED => s.library.unwatched(user, since).await,
                    _ => s.library.in_progress(user, since).await,
                };
                items.map_err(host_error).and_then(to_value)
            }
            h::LIBRARY_PROGRESS => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let user: Uuid = arg(&params, "user_id")?;
                let item: Uuid = arg(&params, "item_id")?;
                s.library
                    .progress(user, item)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_SET_EXTERNAL_ID => {
                self.require(plugin_id, permissions::LIBRARY_WRITE)?;
                let item: Uuid = arg(&params, "item_id")?;
                let provider: String = arg(&params, "provider")?;
                let id: Option<String> = arg(&params, "id")?;
                s.library
                    .set_external_id(plugin_id, item, &provider, id.as_deref())
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::LIBRARY_SET_POSITION => {
                self.require(plugin_id, permissions::LIBRARY_WRITE)?;
                let user: Uuid = arg(&params, "user_id")?;
                let item: Uuid = arg(&params, "item_id")?;
                let position: u64 = arg(&params, "position_ms")?;
                let at = time_arg(&params, "at")?;
                s.library
                    .set_position_at(plugin_id, user, item, position, at)
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::LIBRARY_FILES => {
                // issues file paths in the roots
                self.require(plugin_id, permissions::FILES_READ)?;
                let root: Option<Uuid> = arg(&params, "root_id")?;
                let after: Option<Uuid> = arg(&params, "after")?;
                let limit: u32 = arg::<Option<u32>>(&params, "limit")?
                    .unwrap_or(100)
                    .clamp(1, 500);
                s.library
                    .library_files(root, after, limit)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_SEGMENT_FILES => {
                // issues file paths on the server
                self.require(plugin_id, permissions::FILES_READ)?;
                let after: Option<Uuid> = arg(&params, "after")?;
                let limit: u32 = arg::<Option<u32>>(&params, "limit")?
                    .unwrap_or(100)
                    .clamp(1, 500);
                s.library
                    .segment_files(plugin_id, after, limit)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_SET_SEGMENTS => {
                self.require(plugin_id, permissions::LIBRARY_WRITE)?;
                let file: Uuid = arg(&params, "file_id")?;
                let segments: Vec<kinovna_extensions::segments::MediaSegment> =
                    arg(&params, "segments")?;
                s.library
                    .set_segments(plugin_id, file, segments)
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::LIBRARY_IS_WATCHED => {
                self.require(plugin_id, permissions::LIBRARY_READ)?;
                let user: Uuid = arg(&params, "user_id")?;
                let item: Uuid = arg(&params, "item_id")?;
                s.library
                    .is_watched(user, item)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_SET_WATCHED => {
                self.require(plugin_id, permissions::LIBRARY_WRITE)?;
                let user: Uuid = arg(&params, "user_id")?;
                let item: Uuid = arg(&params, "item_id")?;
                let watched: bool = arg(&params, "watched")?;
                let at = time_arg(&params, "at")?;
                // origin = plugin, the event is not returned to it
                s.library
                    .set_watched_at(plugin_id, user, item, watched, at)
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::LIBRARY_IMPORT => {
                self.require(plugin_id, permissions::LIBRARY_IMPORT)?;
                let request: ImportRequest = arg(&params, "request")?;
                s.import
                    .import(plugin_id, request)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_MIRROR => {
                self.require(plugin_id, permissions::LIBRARY_IMPORT)?;
                let request: MirrorRequest = arg(&params, "request")?;
                s.mirror
                    .mirror(plugin_id, request)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIBRARY_MIRROR_FINISH => {
                self.require(plugin_id, permissions::LIBRARY_IMPORT)?;
                let title: Uuid = arg(&params, "title_id")?;
                s.mirror
                    .finish_title(plugin_id, title)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::NOTIFY => {
                self.require(plugin_id, permissions::NOTIFICATIONS)?;
                let notify: Notify = serde_json::from_value(params).map_err(|e| RpcError {
                    code: codes::INVALID_PARAMS,
                    message: format!("invalid notification: {e}"),
                    data: None,
                })?;
                // by permission only to the plugin own permissions
                if let Some(permission) = &notify.permission
                    && !own_permission(plugin_id, permission)
                {
                    return Err(RpcError {
                        code: codes::PERMISSION_DENIED,
                        message: format!(
                            "plugin {plugin_id} may only notify by plugin.{plugin_id}.* permissions"
                        ),
                        data: None,
                    });
                }
                s.notifier
                    .notify(&format!("plugin:{plugin_id}"), notify)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::USERS_LIST => {
                self.require(plugin_id, permissions::USERS_READ)?;
                s.directory
                    .users()
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::USERS_SET_ACCESS => {
                self.require(plugin_id, permissions::USERS_ACCESS)?;
                let user: Uuid = arg(&params, "user_id")?;
                let until = time_arg(&params, "until")?;
                s.directory
                    .set_access(user, until)
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::LISTS => {
                self.require(plugin_id, permissions::LISTS)?;
                let user: Uuid = arg(&params, "user_id")?;
                s.lists
                    .lists(user)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIST_ITEMS => {
                self.require(plugin_id, permissions::LISTS)?;
                let list: Uuid = arg(&params, "list_id")?;
                s.lists
                    .list_items(list)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIST_ENSURE => {
                self.require(plugin_id, permissions::LISTS)?;
                let user: Uuid = arg(&params, "user_id")?;
                let spec: ListSpec = arg(&params, "spec")?;
                s.lists
                    .ensure_list(plugin_id, user, spec)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::LIST_LINK => {
                self.require(plugin_id, permissions::LISTS)?;
                let list: Uuid = arg(&params, "list_id")?;
                let external: Option<String> = arg(&params, "external_id")?;
                s.lists
                    .link_list(plugin_id, list, external.as_deref())
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::LIST_ADD | h::LIST_REMOVE => {
                self.require(plugin_id, permissions::LISTS)?;
                let list: Uuid = arg(&params, "list_id")?;
                let item: Uuid = arg(&params, "item_id")?;
                let result = if method == h::LIST_ADD {
                    s.lists.add_to_list(plugin_id, list, item).await
                } else {
                    s.lists.remove_from_list(plugin_id, list, item).await
                };
                result.map_err(host_error)?;
                Ok(Value::Null)
            }
            h::FILES_ROOTS => {
                self.require(plugin_id, permissions::FILES_READ)?;
                s.files.roots().await.map_err(host_error).and_then(to_value)
            }
            h::FILES_LIST | h::FILES_STAT => {
                self.require(plugin_id, permissions::FILES_READ)?;
                let root: Uuid = arg(&params, "root_id")?;
                let path: String = arg::<Option<String>>(&params, "path")?.unwrap_or_default();
                if method == h::FILES_LIST {
                    s.files
                        .list(root, &path)
                        .await
                        .map_err(host_error)
                        .and_then(to_value)
                } else {
                    s.files
                        .stat(root, &path)
                        .await
                        .map_err(host_error)
                        .and_then(to_value)
                }
            }
            h::FILES_MKDIR => {
                self.require(plugin_id, permissions::FILES_WRITE)?;
                let root: Uuid = arg(&params, "root_id")?;
                let path: String = arg(&params, "path")?;
                s.files
                    .mkdir(plugin_id, root, &path)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::FILES_MOVE => {
                self.require(plugin_id, permissions::FILES_WRITE)?;
                let from: FileTarget = arg(&params, "from")?;
                let to: FileTarget = arg(&params, "to")?;
                s.files
                    .move_to(plugin_id, from, to)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::FILES_DELETE => {
                self.require(plugin_id, permissions::FILES_WRITE)?;
                let root: Uuid = arg(&params, "root_id")?;
                let path: String = arg(&params, "path")?;
                let recursive: bool = arg::<Option<bool>>(&params, "recursive")?.unwrap_or(false);
                s.files
                    .delete(plugin_id, root, &path, recursive)
                    .await
                    .map_err(host_error)?;
                Ok(Value::Null)
            }
            h::FILES_READ => {
                self.require(plugin_id, permissions::FILES_READ)?;
                let root: Uuid = arg(&params, "root_id")?;
                let path: String = arg(&params, "path")?;
                let max: u64 = arg::<Option<u64>>(&params, "max_bytes")?.unwrap_or(MAX_READ_BYTES);
                s.files
                    .read(root, &path, max.min(MAX_READ_BYTES))
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::FILES_WRITE => {
                self.require(plugin_id, permissions::FILES_WRITE)?;
                let root: Uuid = arg(&params, "root_id")?;
                let path: String = arg(&params, "path")?;
                let data: String = arg(&params, "data_base64")?;
                let data = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, data)
                    .map_err(|e| RpcError {
                        code: codes::INVALID_PARAMS,
                        message: format!("invalid data_base64: {e}"),
                        data: None,
                    })?;
                if data.len() as u64 > MAX_WRITE_BYTES {
                    return Err(RpcError {
                        code: codes::INVALID_PARAMS,
                        message: format!("file is larger than {MAX_WRITE_BYTES} bytes"),
                        data: Some(json!({ "kind": "invalid" })),
                    });
                }
                s.files
                    .write(plugin_id, root, &path, data)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::FILES_UPLOAD => {
                self.require(plugin_id, permissions::FILES_WRITE)?;
                let user: Uuid = arg(&params, "user_id")?;
                let target: FileTarget = arg(&params, "target")?;
                let size: u64 = arg(&params, "size")?;
                s.files
                    .upload(plugin_id, user, target, size)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::FILES_MEDIA_INFO => {
                self.require(plugin_id, permissions::FILES_READ)?;
                let root: Uuid = arg(&params, "root_id")?;
                let path: String = arg(&params, "path")?;
                s.files
                    .media_info(root, &path)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::FILES_SUBTITLE_TEXT => {
                self.require(plugin_id, permissions::FILES_READ)?;
                let track: String = arg(&params, "track_ref")?;
                s.files
                    .subtitle_text(&track)
                    .await
                    .map_err(host_error)
                    .and_then(to_value)
            }
            h::SYSTEM_READ | h::SYSTEM_MANAGE => {
                let (permission, allowed) = if method == h::SYSTEM_READ {
                    (permissions::SYSTEM_READ, system_ops::READ)
                } else {
                    (permissions::SYSTEM_MANAGE, system_ops::MANAGE)
                };
                self.require(plugin_id, permission)?;
                let user: Uuid = arg(&params, "user_id")?;
                let op: String = arg(&params, "op")?;
                if !allowed.contains(&op.as_str()) {
                    return Err(RpcError {
                        code: codes::INVALID_PARAMS,
                        message: format!("unknown operation {op} for {method}"),
                        data: Some(json!({ "kind": "invalid" })),
                    });
                }
                let op_params = params.get("params").cloned().unwrap_or(Value::Null);
                tracing::debug!(plugin = plugin_id, user = %user, op, "plugin system call");
                s.system
                    .call(user, &op, op_params)
                    .await
                    .map_err(host_error)
            }
            h::TASK_PROGRESS => {
                let run: Uuid = arg(&params, "run_id")?;
                let progress: f64 = arg(&params, "progress")?;
                if let Some(tx) = self.progress.lock().expect("progress").get(&run) {
                    let _ = tx.send(progress);
                }
                Ok(Value::Null)
            }
            other => Err(RpcError {
                code: codes::METHOD_NOT_FOUND,
                message: format!("unknown host method {other}"),
                data: Some(json!({ "kind": "unsupported" })),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::own_permission;

    #[test]
    fn plugin_notifies_only_by_own_permissions() {
        assert!(own_permission("requests", "plugin.requests.manage"));
        assert!(!own_permission("requests", "plugin.requests.*"));
        assert!(!own_permission("requests", "plugin.requests."));
        assert!(!own_permission("requests", "plugin.trakt.use"));
        assert!(!own_permission("requests", "plugin.requestsx.manage"));
        assert!(!own_permission("requests", "users.manage"));
        assert!(!own_permission("requests", "*"));
    }
}
