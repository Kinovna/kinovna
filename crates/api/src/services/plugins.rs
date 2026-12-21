//! Runtime plugin management, modeled on Terraform:
//! package installation (a file or a catalog with SHA-256), enabling/disabling, updates
//! and uninstallation without a server restart. An enabled plugin runs as a process and its extension points
//! are in the registry; the plugin's settings are added to the settings registry.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use kinovna_db::plugins::{self as db, PluginRow};
use kinovna_domain::settings::{SettingsRegistry, keys};
use kinovna_extensions::host::{KvStore, SettingsView};
use kinovna_plugin_sdk::protocol::PluginInfo;
use kinovna_plugins::catalog::{self, CatalogIndex};
use kinovna_plugins::host::{HostServices, StandardHost};
use kinovna_plugins::package::{self, PackageManifest};
use kinovna_plugins::process::PluginProcess;
use kinovna_plugins::{PluginError, adapters};
use serde_json::json;
use sqlx::types::Json;
use time::OffsetDateTime;

use crate::error::{AppError, AppResult};
use crate::services::host::HostKv;
use crate::services::host_files::HostFiles;
use crate::services::library_host::HostLibrary;
use crate::services::library_import::HostImport;
use crate::services::lists::HostLists;
use crate::services::user_settings::HostUserSettings;
use crate::state::AppState;

/// Running plugins and the host API (filled in at startup, [`start`]).
#[derive(Default)]
pub struct Plugins {
    host: OnceLock<Arc<StandardHost>>,
    processes: Mutex<HashMap<String, Arc<PluginProcess>>>,
}

impl Plugins {
    /// Description of a running plugin (from `initialize`).
    pub fn info(&self, id: &str) -> Option<PluginInfo> {
        self.processes
            .lock()
            .expect("plugins")
            .get(id)
            .and_then(|p| p.info())
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.processes.lock().expect("plugins").contains_key(id)
    }
}

impl From<PluginError> for AppError {
    fn from(err: PluginError) -> Self {
        match err {
            PluginError::Io(e) => AppError::internal(e),
            other => AppError::BadRequest(other.to_string()),
        }
    }
}

/// Server settings for the plugin host API (always a current snapshot).
struct LiveSettings(AppState);

impl SettingsView for LiveSettings {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        let snapshot = self.0.settings().snapshot();
        snapshot.registry().get(key)?;
        Some(snapshot.value(key))
    }
}

fn host(state: &AppState) -> Arc<StandardHost> {
    Arc::clone(state.plugins().host.get_or_init(|| {
        let kv_state = state.clone();
        StandardHost::new(HostServices {
            settings: Arc::new(LiveSettings(state.clone())),
            users: Arc::new(HostUserSettings(state.clone())),
            library: Arc::new(HostLibrary(state.clone())),
            lists: Arc::new(HostLists(state.clone())),
            files: Arc::new(HostFiles(state.clone())),
            import: Arc::new(HostImport(state.clone())),
            mirror: Arc::new(HostImport(state.clone())),
            directory: Arc::new(HostImport(state.clone())),
            notifier: Arc::new(crate::services::notifications::HostNotifier(state.clone())),
            system: Arc::new(crate::services::system_host::HostSystem::new(state.clone())),
            kv: Arc::new(move |plugin_id: &str| -> Arc<dyn KvStore> {
                Arc::new(HostKv::new(kv_state.clone(), plugin_id))
            }),
        })
    }))
}

pub fn plugins_dir(state: &AppState) -> PathBuf {
    state.config().data_dir.join("plugins")
}

fn install_dir(state: &AppState, id: &str, version: &str) -> PathBuf {
    plugins_dir(state).join(id).join(version)
}

/// Web UI folder of the installed plugin version (`None` = the plugin does not exist).
pub async fn ui_dir(state: &AppState, id: &str) -> AppResult<Option<PathBuf>> {
    Ok(db::get(state.db(), id)
        .await?
        .map(|row| install_dir(state, &row.id, &row.version).join("ui")))
}

fn executable(state: &AppState, row: &PluginRow) -> PathBuf {
    install_dir(state, &row.id, &row.version).join(&row.executable)
}

/// Settings registry according to the current extensions (a plugin added or removed settings).
async fn refresh_settings(state: &AppState) -> AppResult<()> {
    let registry = Arc::new(SettingsRegistry::new(&state.extensions().settings()));
    let keyring = state.secrets().current().keyring().clone();
    state
        .settings()
        .set_registry(registry, state.db(), &keyring)
        .await
        .map_err(|e| AppError::Unavailable(e.to_string()))
}

/// Starts the plugin and wires up its extension points. An error is stored with the plugin.
async fn activate(state: &AppState, row: &PluginRow) -> AppResult<PluginInfo> {
    let host = host(state);
    let process = PluginProcess::new(
        &row.id,
        executable(state, row),
        plugins_dir(state).join(&row.id).join("data"),
        Arc::clone(&host) as Arc<dyn kinovna_plugins::host::HostApi>,
    );
    // permissions = those approved at installation (the plugin cannot take more at runtime)
    host.grant(&row.id, row.permissions());
    let info = match process.start().await {
        Ok(info) => info,
        Err(err) => {
            host.revoke(&row.id);
            let message = err.to_string();
            db::set_error(state.db(), &row.id, Some(&message)).await?;
            return Err(AppError::Unavailable(format!(
                "plugin {} failed to start: {message}",
                row.id
            )));
        }
    };
    let ext = adapters::extensions(&process, &info, &host);
    state.extensions().set_plugin(&row.id, ext);
    if let Some(old) = state
        .plugins()
        .processes
        .lock()
        .expect("plugins")
        .insert(row.id.clone(), Arc::clone(&process))
    {
        tokio::spawn(async move { old.stop().await });
    }
    db::set_error(state.db(), &row.id, None).await?;
    refresh_settings(state).await?;
    tracing::info!(plugin = row.id, version = row.version, "plugin started");
    Ok(info)
}

/// Detaches the plugin from the core and ends its process.
async fn deactivate(state: &AppState, id: &str) -> AppResult<()> {
    state.extensions().remove_plugin(id);
    host(state).revoke(id);
    let process = state
        .plugins()
        .processes
        .lock()
        .expect("plugins")
        .remove(id);
    if let Some(process) = process {
        process.stop().await;
    }
    refresh_settings(state).await
}

/// How many times to try starting a plugin at startup when it fails temporarily (database, network).
const STARTUP_ATTEMPTS: u32 = 3;

/// An error that retrying may resolve (overloaded database, unavailable service).
fn is_transient(err: &AppError) -> bool {
    matches!(
        err,
        AppError::Internal(_) | AppError::Unavailable(_) | AppError::Busy { .. }
    )
}

/// Starts enabled plugins (at server startup). An error in one plugin does not stop the others.
pub fn start(state: &AppState) {
    let _ = host(state);
    let state = state.clone();
    tokio::spawn(async move {
        // the database is often overloaded at startup (catching up on jobs): keep retrying until they load,
        // otherwise the plugins would be missing until the next restart
        let mut wait = std::time::Duration::from_secs(5);
        let rows = loop {
            match db::list(state.db()).await {
                Ok(rows) => break rows,
                Err(err) => {
                    tracing::error!(error = %err, retry_in = ?wait, "cannot load plugins");
                    tokio::time::sleep(wait).await;
                    wait = (wait * 2).min(std::time::Duration::from_secs(60));
                }
            }
        };
        for row in rows.into_iter().filter(|r| r.enabled) {
            for attempt in 1..=STARTUP_ATTEMPTS {
                match activate(&state, &row).await {
                    Ok(_) => break,
                    Err(err) if attempt < STARTUP_ATTEMPTS && is_transient(&err) => {
                        tracing::warn!(plugin = row.id, error = %err, attempt, "plugin not started, retrying");
                        tokio::time::sleep(std::time::Duration::from_secs(10 * u64::from(attempt)))
                            .await;
                    }
                    Err(err) => {
                        tracing::warn!(plugin = row.id, error = %err, "plugin not started");
                        break;
                    }
                }
            }
        }
    });
}

/// Ends the plugin processes (server shutdown).
pub async fn shutdown(state: &AppState) {
    let processes: Vec<_> = state
        .plugins()
        .processes
        .lock()
        .expect("plugins")
        .drain()
        .map(|(_, p)| p)
        .collect();
    for p in processes {
        p.stop().await;
    }
}

/// Where the package comes from.
pub enum Source {
    File,
    Catalog { url: String },
}

/// Reads the package manifest (preview before installation: what the plugin is and what permissions it wants).
pub fn inspect(bytes: &[u8]) -> AppResult<PackageManifest> {
    Ok(package::read_manifest(bytes)?)
}

/// Installs (or updates) the plugin from a package and enables it. If it fails to start,
/// it stays installed and disabled with an error.
pub async fn install(state: &AppState, bytes: &[u8], source: Source) -> AppResult<PluginRow> {
    let manifest = package::read_manifest(bytes)?;
    let previous = db::get(state.db(), &manifest.id).await?;
    let dir = install_dir(state, &manifest.id, &manifest.version);
    // a running version cannot be overwritten under the process
    if previous.is_some() {
        deactivate(state, &manifest.id).await?;
    }
    let dir_for_unpack = dir.clone();
    let bytes_owned = bytes.to_vec();
    let manifest_for_unpack = manifest.clone();
    tokio::task::spawn_blocking(move || {
        package::unpack(&bytes_owned, &manifest_for_unpack, &dir_for_unpack)
    })
    .await
    .map_err(AppError::internal)??;

    let now = OffsetDateTime::now_utc();
    let (source, catalog_url) = match source {
        Source::File => ("file", None),
        Source::Catalog { url } => ("catalog", Some(url)),
    };
    let row = PluginRow {
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: manifest.description.clone(),
        author: manifest.author.clone(),
        homepage: manifest.homepage.clone(),
        executable: manifest.executable.clone(),
        source: source.into(),
        catalog_url,
        sha256: package::sha256_hex(bytes),
        permissions: Json(json!(manifest.permissions)),
        enabled: true,
        auto_update: previous.as_ref().is_none_or(|p| p.auto_update),
        last_error: None,
        installed_at: previous.as_ref().map_or(now, |p| p.installed_at),
        updated_at: now,
    };
    db::upsert(state.db(), &row).await?;
    // the old version is deleted only after the new one installs successfully
    if let Some(old) = previous.filter(|p| p.version != manifest.version) {
        let _ = std::fs::remove_dir_all(install_dir(state, &old.id, &old.version));
    }
    if let Err(err) = activate(state, &row).await {
        db::set_enabled(state.db(), &row.id, false).await?;
        return Err(err);
    }
    tracing::info!(plugin = row.id, version = row.version, "plugin installed");
    Ok(db::get(state.db(), &row.id).await?.unwrap_or(row))
}

pub async fn set_enabled(state: &AppState, id: &str, enabled: bool) -> AppResult<()> {
    let row = db::get(state.db(), id).await?.ok_or(AppError::NotFound)?;
    if enabled {
        activate(state, &row).await?;
    } else {
        deactivate(state, id).await?;
    }
    db::set_enabled(state.db(), id, enabled).await?;
    Ok(())
}

/// Process restart (e.g. after an error).
pub async fn restart(state: &AppState, id: &str) -> AppResult<()> {
    let row = db::get(state.db(), id).await?.ok_or(AppError::NotFound)?;
    if !row.enabled {
        return Err(AppError::Conflict("plugin is disabled".into()));
    }
    deactivate(state, id).await?;
    activate(state, &row).await.map(|_| ())
}

/// Uninstall; `purge` also deletes the plugin's settings and data.
pub async fn uninstall(state: &AppState, id: &str, purge: bool) -> AppResult<()> {
    db::get(state.db(), id).await?.ok_or(AppError::NotFound)?;
    deactivate(state, id).await?;
    db::delete(state.db(), id).await?;
    if purge {
        db::purge_data(state.db(), id).await?;
    }
    let _ = std::fs::remove_dir_all(plugins_dir(state).join(id));
    tracing::info!(plugin = id, purge, "plugin uninstalled");
    Ok(())
}

/// Catalogs from settings (`name` → URL).
pub fn catalogs(state: &AppState) -> Vec<(String, String)> {
    state
        .settings()
        .snapshot()
        .value(keys::PLUGIN_CATALOGS)
        .as_object()
        .map(|o| {
            // the same URL under several names is one catalog (the first name wins)
            let mut seen = std::collections::HashSet::new();
            o.iter()
                .filter_map(|(name, url)| url.as_str().map(|u| (name.clone(), u.trim().to_owned())))
                .filter(|(_, url)| seen.insert(url.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// Indexes of all catalogs (an error in one catalog is returned with it).
pub async fn fetch_catalogs(
    state: &AppState,
) -> Vec<(String, String, Result<CatalogIndex, String>)> {
    let mut out = Vec::new();
    for (name, url) in catalogs(state) {
        let result = catalog::fetch(state.http(), &url)
            .await
            .map_err(|e| e.to_string());
        out.push((name, url, result));
    }
    out
}

/// Installation or update of a plugin from a catalog (the latest version for the server platform).
/// The latest plugin package for this platform across catalogs (the `preferred` catalog wins
/// on the same version). Returns the catalog URL, the version, the absolute package URL and the SHA-256.
pub async fn find_in_catalogs(
    state: &AppState,
    id: &str,
    preferred: Option<&str>,
) -> AppResult<Option<CatalogHit>> {
    let mut best: Option<CatalogHit> = None;
    for (_, url, index) in fetch_catalogs(state).await {
        let Ok(index) = index else { continue };
        let Some((version, pkg)) = index
            .plugins
            .iter()
            .find(|p| p.id == id)
            .and_then(catalog::latest_for_platform)
        else {
            continue;
        };
        let hit = CatalogHit {
            package_url: catalog::resolve(&url, &pkg.url)?,
            catalog_url: url,
            version: version.version.clone(),
            sha256: pkg.sha256.clone(),
        };
        let better = match &best {
            None => true,
            Some(b) => match package::compare_versions(&hit.version, &b.version) {
                std::cmp::Ordering::Greater => true,
                std::cmp::Ordering::Equal => preferred == Some(hit.catalog_url.as_str()),
                std::cmp::Ordering::Less => false,
            },
        };
        if better {
            best = Some(hit);
        }
    }
    Ok(best)
}

/// Package in a catalog.
pub struct CatalogHit {
    pub catalog_url: String,
    pub version: String,
    pub package_url: String,
    pub sha256: String,
}

/// Downloads and verifies a package from a catalog (the ID in the package must match).
async fn download_hit(
    state: &AppState,
    hit: &CatalogHit,
    id: &str,
) -> AppResult<(Vec<u8>, PackageManifest)> {
    let bytes = catalog::download(state.http(), &hit.package_url, &hit.sha256).await?;
    let manifest = package::read_manifest(&bytes)?;
    if manifest.id != id {
        return Err(AppError::BadRequest(format!(
            "catalog entry {id} contains plugin {}",
            manifest.id
        )));
    }
    Ok((bytes, manifest))
}

pub async fn install_from_catalog(
    state: &AppState,
    catalog_url: &str,
    id: &str,
) -> AppResult<PluginRow> {
    if !catalogs(state).iter().any(|(_, u)| u == catalog_url) {
        return Err(AppError::field("catalog_url", "unknown catalog"));
    }
    let index = catalog::fetch(state.http(), catalog_url).await?;
    let plugin = index
        .plugins
        .iter()
        .find(|p| p.id == id)
        .ok_or(AppError::NotFound)?;
    let (version, pkg) = catalog::latest_for_platform(plugin).ok_or_else(|| {
        let (os, arch) = package::platform();
        AppError::Conflict(format!("no package of {id} for {os}/{arch}"))
    })?;
    let hit = CatalogHit {
        catalog_url: catalog_url.to_owned(),
        version: version.version.clone(),
        package_url: catalog::resolve(catalog_url, &pkg.url)?,
        sha256: pkg.sha256.clone(),
    };
    let (bytes, _) = download_hit(state, &hit, id).await?;
    install(
        state,
        &bytes,
        Source::Catalog {
            url: catalog_url.to_owned(),
        },
    )
    .await
}

/// Result of an automatic update.
#[derive(Debug, Default, serde::Serialize)]
pub struct UpdateReport {
    /// `id verze → verze`
    pub updated: Vec<String>,
    /// The new version wants additional permissions: it waits for a manual update.
    pub needs_approval: Vec<String>,
    pub failed: Vec<String>,
    /// Plugins are up to date.
    pub up_to_date: usize,
    /// Automatic update disabled (on the plugin), or the plugin is disabled.
    pub skipped: usize,
}

/// The "Update plugins" job: installs newer versions from catalogs. A plugin from a file
/// is taken over by a catalog with the same ID. A version with new permissions is never installed automatically.
pub async fn update_all(
    state: &AppState,
    progress: &dyn kinovna_extensions::jobs::ProgressReporter,
) -> AppResult<UpdateReport> {
    let mut report = UpdateReport::default();
    if !state.settings().snapshot().bool(keys::PLUGIN_AUTO_UPDATE) {
        return Ok(report);
    }
    let rows = db::list(state.db()).await?;
    let total = rows.len().max(1) as f64;
    for (i, row) in rows.into_iter().enumerate() {
        progress.report(i as f64 / total);
        if !row.auto_update || !row.enabled {
            report.skipped += 1;
            continue;
        }
        let hit = match find_in_catalogs(state, &row.id, row.catalog_url.as_deref()).await? {
            Some(h) if package::compare_versions(&h.version, &row.version).is_gt() => h,
            _ => {
                report.up_to_date += 1;
                continue;
            }
        };
        let label = format!("{} {} → {}", row.id, row.version, hit.version);
        let result = async {
            let (bytes, manifest) = download_hit(state, &hit, &row.id).await?;
            let approved = row.permissions();
            let extra: Vec<&String> = manifest
                .permissions
                .iter()
                .filter(|p| !approved.contains(p))
                .collect();
            if !extra.is_empty() {
                return Ok::<_, AppError>(Some(format!(
                    "{label} (new permissions: {})",
                    extra
                        .iter()
                        .map(|p| p.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            install(
                state,
                &bytes,
                Source::Catalog {
                    url: hit.catalog_url.clone(),
                },
            )
            .await?;
            Ok(None)
        }
        .await;
        match result {
            Ok(None) => {
                tracing::info!(
                    plugin = row.id,
                    version = hit.version,
                    "plugin updated automatically"
                );
                report.updated.push(label);
            }
            Ok(Some(approval)) => report.needs_approval.push(approval),
            Err(err) => {
                tracing::warn!(plugin = row.id, error = %err, "automatic plugin update failed");
                report.failed.push(format!("{label}: {err}"));
            }
        }
    }
    progress.report(1.0);
    Ok(report)
}
