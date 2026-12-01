//! Core services for extensions: fills the `HostCell`s
//! that extensions received when the registry was built, once the server state is running.

use std::sync::Arc;

use kinovna_db::plugin_kv;
use kinovna_extensions::host::{HostCell, KvStore, LibraryHost, UserSettings};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde_json::Value;
use time::OffsetDateTime;

use crate::services::library_host::HostLibrary;
use crate::services::user_settings::HostUserSettings;
use crate::state::AppState;

/// Cells with core services for built-in extensions.
#[derive(Default, Clone)]
pub struct HostCells {
    pub library: Arc<HostCell<dyn LibraryHost>>,
    pub user_settings: Arc<HostCell<dyn UserSettings>>,
}

impl HostCells {
    /// KV storage in the extension's namespace (filled in `install`).
    pub fn kv(&self) -> Arc<HostCell<dyn KvStore>> {
        Arc::new(HostCell::default())
    }

    /// Fills the cells with services over the running server state.
    pub fn install(&self, state: &AppState, kv: &[(&str, &Arc<HostCell<dyn KvStore>>)]) {
        self.library.set(Arc::new(HostLibrary(state.clone())));
        self.user_settings
            .set(Arc::new(HostUserSettings(state.clone())));
        for (plugin_id, cell) in kv {
            cell.set(Arc::new(HostKv {
                state: state.clone(),
                plugin_id: (*plugin_id).to_owned(),
            }));
        }
    }
}

/// `plugin_kv` for one extension.
pub struct HostKv {
    state: AppState,
    plugin_id: String,
}

impl HostKv {
    pub fn new(state: AppState, plugin_id: &str) -> Self {
        Self {
            state,
            plugin_id: plugin_id.to_owned(),
        }
    }
}

fn ext(err: impl std::fmt::Display) -> ExtError {
    ExtError::Other(err.to_string())
}

#[async_trait]
impl KvStore for HostKv {
    async fn get(&self, key: &str) -> ExtResult<Option<Value>> {
        plugin_kv::get(self.state.db(), &self.plugin_id, key)
            .await
            .map_err(ext)
    }

    async fn set(&self, key: &str, value: Value) -> ExtResult<()> {
        plugin_kv::set(
            self.state.db(),
            &self.plugin_id,
            key,
            &value,
            OffsetDateTime::now_utc(),
        )
        .await
        .map_err(ext)
    }

    async fn delete(&self, key: &str) -> ExtResult<()> {
        plugin_kv::delete(self.state.db(), &self.plugin_id, key)
            .await
            .map_err(ext)
    }
}
