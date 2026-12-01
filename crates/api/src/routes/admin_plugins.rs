//! Plugin management (like Terraform providers): installed, catalogs, installation from a file
//! and from a catalog, enable/disable, restart, update and uninstall at runtime.

use std::collections::HashMap;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::plugins::{self as db, PluginRow};
use kinovna_plugins::catalog;
use kinovna_plugins::package::{self, compare_versions};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::services::plugins::{self as svc, Source};
use crate::state::AppState;

pub const TAG: &str = "admin-plugins";

#[derive(Debug, Serialize, ToSchema)]
pub struct PluginDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub homepage: String,
    /// `file` or `catalog`.
    pub source: String,
    pub catalog_url: Option<String>,
    pub sha256: String,
    pub enabled: bool,
    /// Update automatically from the catalog.
    pub auto_update: bool,
    /// The process is running and connected.
    pub running: bool,
    /// Approved permissions (`library.read`, `library.write`, `network`).
    pub permissions: Vec<String>,
    pub last_error: Option<String>,
    /// What the plugin can do (from its `initialize`), `null` when not running.
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub capabilities: Option<serde_json::Value>,
    /// The plugin has per-user settings (everyone sets them in "My plugins").
    pub has_user_settings: bool,
    /// Newer version in the catalog (filled in by the catalog list).
    pub update_available: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub installed_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
}

fn dto(state: &AppState, row: PluginRow) -> PluginDto {
    let info = state.plugins().info(&row.id);
    PluginDto {
        running: state.plugins().is_running(&row.id),
        has_user_settings: info.as_ref().is_some_and(|i| !i.user_settings.is_empty()),
        capabilities: info.map(|i| serde_json::to_value(i.capabilities).unwrap_or_default()),
        permissions: row.permissions(),
        update_available: None,
        id: row.id,
        name: row.name,
        version: row.version,
        description: row.description,
        author: row.author,
        homepage: row.homepage,
        source: row.source,
        catalog_url: row.catalog_url,
        sha256: row.sha256,
        enabled: row.enabled,
        auto_update: row.auto_update,
        last_error: row.last_error,
        installed_at: row.installed_at,
        updated_at: row.updated_at,
    }
}

async fn plugin(state: &AppState, id: &str) -> AppResult<PluginDto> {
    let row = db::get(state.db(), id).await?.ok_or(AppError::NotFound)?;
    Ok(dto(state, row))
}

/// Installed plugins.
#[utoipa::path(
    get,
    path = "/admin/plugins",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<PluginDto>))
)]
pub async fn list_plugins(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsAny>,
) -> AppResult<Json<Vec<PluginDto>>> {
    let rows = db::list(state.db()).await?;
    Ok(Json(rows.into_iter().map(|r| dto(&state, r)).collect()))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PackageDto {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: String,
    pub homepage: String,
    pub os: String,
    pub arch: String,
    pub permissions: Vec<String>,
    pub sha256: String,
    /// Already installed version (update).
    pub installed_version: Option<String>,
}

/// Package preview before installation (body = zip): what the plugin is and what permissions it wants.
#[utoipa::path(
    post,
    path = "/admin/plugins/inspect",
    tag = TAG,
    security(("bearer" = [])),
    request_body(content = Vec<u8>, content_type = "application/zip"),
    responses((status = 200, body = PackageDto), (status = 400, body = Problem))
)]
pub async fn inspect_package(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
    body: Bytes,
) -> AppResult<Json<PackageDto>> {
    let m = svc::inspect(&body)?;
    let installed = db::get(state.db(), &m.id).await?.map(|r| r.version);
    Ok(Json(PackageDto {
        sha256: package::sha256_hex(&body),
        installed_version: installed,
        id: m.id,
        name: m.name,
        version: m.version,
        description: m.description,
        author: m.author,
        homepage: m.homepage,
        os: m.os,
        arch: m.arch,
        permissions: m.permissions,
    }))
}

/// Installation or update from an uploaded package (body = zip). The plugin starts right away.
#[utoipa::path(
    post,
    path = "/admin/plugins/upload",
    tag = TAG,
    security(("bearer" = [])),
    request_body(content = Vec<u8>, content_type = "application/zip"),
    responses(
        (status = 201, body = PluginDto),
        (status = 400, body = Problem, description = "Invalid package"),
        (status = 503, body = Problem, description = "Installed but failed to start")
    )
)]
pub async fn upload_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
    body: Bytes,
) -> AppResult<(StatusCode, Json<PluginDto>)> {
    let row = svc::install(&state, &body, Source::File).await?;
    Ok((StatusCode::CREATED, Json(dto(&state, row))))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogEntryDto {
    pub catalog_name: String,
    pub catalog_url: String,
    pub id: String,
    pub name: String,
    pub description: String,
    pub author: String,
    pub homepage: String,
    pub permissions: Vec<String>,
    /// Latest version for the server's platform (`null` = none for this platform).
    pub latest_version: Option<String>,
    pub notes: Option<String>,
    pub installed_version: Option<String>,
    pub update_available: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogErrorDto {
    pub catalog_name: String,
    pub catalog_url: String,
    pub error: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CatalogDto {
    /// `linux/x86_64` – the server's platform.
    pub platform: String,
    /// Configured catalogs (Settings → Plugins).
    pub catalogs: Vec<String>,
    pub entries: Vec<CatalogEntryDto>,
    pub errors: Vec<CatalogErrorDto>,
}

/// Plugins from all configured catalogs with installation and update information.
#[utoipa::path(
    get,
    path = "/admin/plugins/catalog",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = CatalogDto))
)]
pub async fn plugin_catalog(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
) -> AppResult<Json<CatalogDto>> {
    let installed: HashMap<String, String> = db::list(state.db())
        .await?
        .into_iter()
        .map(|r| (r.id, r.version))
        .collect();
    let mut entries = Vec::new();
    let mut errors = Vec::new();
    let mut catalogs = Vec::new();
    for (name, url, result) in svc::fetch_catalogs(&state).await {
        catalogs.push(name.clone());
        match result {
            Err(error) => errors.push(CatalogErrorDto {
                catalog_name: name,
                catalog_url: url,
                error,
            }),
            Ok(index) => {
                for p in &index.plugins {
                    let latest = catalog::latest_for_platform(p);
                    let installed_version = installed.get(&p.id).cloned();
                    let update_available = match (&latest, &installed_version) {
                        (Some((v, _)), Some(i)) => compare_versions(&v.version, i).is_gt(),
                        _ => false,
                    };
                    entries.push(CatalogEntryDto {
                        catalog_name: name.clone(),
                        catalog_url: url.clone(),
                        id: p.id.clone(),
                        name: p.name.clone(),
                        description: p.description.clone(),
                        author: p.author.clone(),
                        homepage: p.homepage.clone(),
                        permissions: p.permissions.clone(),
                        latest_version: latest.map(|(v, _)| v.version.clone()),
                        notes: latest
                            .map(|(v, _)| v.notes.clone())
                            .filter(|n| !n.is_empty()),
                        installed_version,
                        update_available,
                    });
                }
            }
        }
    }
    let (os, arch) = package::platform();
    Ok(Json(CatalogDto {
        platform: format!("{os}/{arch}"),
        catalogs,
        entries,
        errors,
    }))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct InstallRequest {
    pub catalog_url: String,
    pub id: String,
}

/// Installation (or update) of the latest version from a catalog; SHA-256 verification.
#[utoipa::path(
    post,
    path = "/admin/plugins/install",
    tag = TAG,
    security(("bearer" = [])),
    request_body = InstallRequest,
    responses(
        (status = 201, body = PluginDto),
        (status = 400, body = Problem),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "No package for this platform"),
        (status = 503, body = Problem)
    )
)]
pub async fn install_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
    Json(req): Json<InstallRequest>,
) -> AppResult<(StatusCode, Json<PluginDto>)> {
    let row = svc::install_from_catalog(&state, &req.catalog_url, &req.id).await?;
    Ok((StatusCode::CREATED, Json(dto(&state, row))))
}

/// Update from the catalog the plugin was installed from.
#[utoipa::path(
    post,
    path = "/admin/plugins/{id}/update",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = PluginDto), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn update_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
    Path(id): Path<String>,
) -> AppResult<Json<PluginDto>> {
    let row = db::get(state.db(), &id).await?.ok_or(AppError::NotFound)?;
    // a plugin from a file takes over the catalog with the same ID
    let hit = svc::find_in_catalogs(&state, &id, row.catalog_url.as_deref())
        .await?
        .ok_or_else(|| {
            AppError::Conflict("no catalog offers this plugin; upload the new version".into())
        })?;
    let row = svc::install_from_catalog(&state, &hit.catalog_url, &id).await?;
    Ok(Json(dto(&state, row)))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AutoUpdateRequest {
    pub enabled: bool,
}

/// Automatic plugin update from a catalog (the "Update plugins" job).
#[utoipa::path(
    put,
    path = "/admin/plugins/{id}/auto-update",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    request_body = AutoUpdateRequest,
    responses((status = 200, body = PluginDto), (status = 404, body = Problem))
)]
pub async fn set_auto_update(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
    Path(id): Path<String>,
    Json(req): Json<AutoUpdateRequest>,
) -> AppResult<Json<PluginDto>> {
    if !db::set_auto_update(state.db(), &id, req.enabled).await? {
        return Err(AppError::NotFound);
    }
    Ok(Json(plugin(&state, &id).await?))
}

/// Enable: starts the process and connects the plugin without a server restart.
#[utoipa::path(
    post,
    path = "/admin/plugins/{id}/enable",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = PluginDto), (status = 404, body = Problem), (status = 503, body = Problem))
)]
pub async fn enable_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsConfigure>,
    Path(id): Path<String>,
) -> AppResult<Json<PluginDto>> {
    svc::set_enabled(&state, &id, true).await?;
    Ok(Json(plugin(&state, &id).await?))
}

/// Disable: disconnects the plugin and ends its process. Settings and data stay.
#[utoipa::path(
    post,
    path = "/admin/plugins/{id}/disable",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = PluginDto), (status = 404, body = Problem))
)]
pub async fn disable_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsConfigure>,
    Path(id): Path<String>,
) -> AppResult<Json<PluginDto>> {
    svc::set_enabled(&state, &id, false).await?;
    Ok(Json(plugin(&state, &id).await?))
}

/// Restart of the plugin process.
#[utoipa::path(
    post,
    path = "/admin/plugins/{id}/restart",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path)),
    responses((status = 200, body = PluginDto), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn restart_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsConfigure>,
    Path(id): Path<String>,
) -> AppResult<Json<PluginDto>> {
    svc::restart(&state, &id).await?;
    Ok(Json(plugin(&state, &id).await?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct UninstallQuery {
    /// Also delete the plugin's settings and data (otherwise they stay for a possible reinstall).
    #[serde(default)]
    pub purge: bool,
}

/// Uninstall.
#[utoipa::path(
    delete,
    path = "/admin/plugins/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = String, Path), UninstallQuery),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn uninstall_plugin(
    State(state): State<AppState>,
    _admin: Allowed<perm::PluginsInstall>,
    Path(id): Path<String>,
    Query(q): Query<UninstallQuery>,
) -> AppResult<StatusCode> {
    svc::uninstall(&state, &id, q.purge).await?;
    Ok(StatusCode::NO_CONTENT)
}
