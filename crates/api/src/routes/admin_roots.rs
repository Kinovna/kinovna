//! Storage from the UI (server spec 5.2.3): roots, browsing the disk and files in a root.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use axum::Json;
use axum::extract::{Path as UrlPath, Query, State};
use axum::http::StatusCode;
use kinovna_db::roots::{self, NewRoot, RootCounts, RootRow};
use kinovna_domain::paths::{
    PathError, normalize_excluded, resolve_in_root, split_rel_path, to_rel_path, validate_root_dir,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::services::scan::ScanStatus;
use crate::services::watcher;
use crate::state::AppState;

pub const TAG: &str = "admin-storage";

/// File extensions offered in the root browser.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "ts", "m2ts", "webm", "wmv", "mpg",
];

#[derive(Debug, Serialize, ToSchema)]
pub struct DiskSpace {
    pub free_bytes: u64,
    pub total_bytes: u64,
}

pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    Some(DiskSpace {
        free_bytes: fs4::available_space(path).ok()?,
        total_bytes: fs4::total_space(path).ok()?,
    })
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RootStatus {
    /// The directory exists and is readable.
    pub available: bool,
    pub disk: Option<DiskSpace>,
    /// Number of files in the library.
    pub files: i64,
    /// Number of files in the `missing` state.
    pub missing: i64,
    /// Scan findings awaiting approval.
    pub pending: i64,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct RootDto {
    pub id: Uuid,
    pub name: String,
    pub mount_path: String,
    pub writable: bool,
    pub active: bool,
    pub scan_enabled: bool,
    pub watch_enabled: bool,
    /// Folders the scan and change watching skip (relative paths, e.g. `Temp`). System
    /// folders (`#recycle`, `@eaDir`, hidden) are always skipped.
    pub excluded_paths: Vec<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
    pub status: RootStatus,
    /// Last scan since the server started.
    pub scan: Option<ScanStatus>,
}

fn root_dto(state: &AppState, r: RootRow, counts: RootCounts) -> RootDto {
    let path = Path::new(&r.mount_path);
    let available = std::fs::read_dir(path).is_ok();
    RootDto {
        status: RootStatus {
            available,
            disk: available.then(|| disk_space(path)).flatten(),
            files: counts.files,
            missing: counts.missing,
            pending: counts.pending,
        },
        scan: state.scans().get(r.id),
        id: r.id,
        name: r.name,
        mount_path: r.mount_path,
        writable: r.writable,
        active: r.active,
        scan_enabled: r.scan_enabled,
        watch_enabled: r.watch_enabled,
        excluded_paths: r.excluded_paths.0,
        created_at: r.created_at,
        updated_at: r.updated_at,
    }
}

async fn counts_for(state: &AppState) -> AppResult<HashMap<Uuid, RootCounts>> {
    Ok(roots::counts(state.db()).await?.into_iter().collect())
}

pub async fn load_root(state: &AppState, id: Uuid) -> AppResult<RootRow> {
    roots::get(state.db(), id).await?.ok_or(AppError::NotFound)
}

fn check_name(name: &str) -> AppResult<String> {
    let name = name.trim();
    if !(1..=128).contains(&name.chars().count()) {
        return Err(AppError::field("name", "name must be 1–128 characters"));
    }
    Ok(name.to_owned())
}

/// Excluded folders: relative paths (without `..`), no duplicates, at most 100.
fn check_excluded(list: &[String]) -> AppResult<Vec<String>> {
    if list.len() > 100 {
        return Err(AppError::field(
            "excluded_paths",
            "at most 100 excluded folders",
        ));
    }
    let mut out: Vec<String> = Vec::with_capacity(list.len());
    for entry in list {
        let path = normalize_excluded(entry)
            .filter(|p| p.chars().count() <= 512)
            .ok_or_else(|| {
                AppError::field("excluded_paths", format!("invalid folder path: {entry}"))
            })?;
        if !out.contains(&path) {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn check_path(state: &AppState, path: &str) -> AppResult<PathBuf> {
    validate_root_dir(&state.config().media_base, Path::new(path.trim()))
        .map_err(|e| AppError::field("path", e.to_string()))
}

/// Verifies writing with a test file (only for `writable`).
fn check_writable(path: &Path) -> AppResult<()> {
    let probe = path.join(format!(".kinovna-write-test-{}", Uuid::new_v4()));
    std::fs::write(&probe, b"kinovna")
        .and_then(|()| std::fs::remove_file(&probe))
        .map_err(|e| {
            // reason from the system (e.g. "Read-only file system", "Permission denied" from a NAS)
            AppError::field(
                "writable",
                format!("server cannot write to the directory: {e}"),
            )
        })
}

/// Storage roots with status (disk space, file counts).
#[utoipa::path(get, path = "/admin/roots", tag = TAG, security(("bearer" = [])), responses((status = 200, body = Vec<RootDto>)))]
pub async fn list_roots(
    State(state): State<AppState>,
    _admin: Allowed<perm::StorageBrowse>,
) -> AppResult<Json<Vec<RootDto>>> {
    let counts = counts_for(&state).await?;
    let list = roots::list(state.db()).await?;
    Ok(Json(
        list.into_iter()
            .map(|r| {
                let c = counts.get(&r.id).copied().unwrap_or_default();
                root_dto(&state, r, c)
            })
            .collect(),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateRoot {
    pub name: String,
    /// Absolute path under `KINOVNA_MEDIA_BASE` (selected via `/admin/system/browse`).
    pub path: String,
    #[serde(default)]
    pub writable: bool,
    #[serde(default)]
    pub scan_enabled: bool,
    #[serde(default)]
    pub watch_enabled: bool,
    /// Folders the scan and change watching skip (relative paths).
    #[serde(default)]
    pub excluded_paths: Vec<String>,
}

/// Adds a root. The server verifies that the directory exists, is readable and, for `writable`, also writable.
#[utoipa::path(
    post,
    path = "/admin/roots",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateRoot,
    responses((status = 201, body = RootDto), (status = 409, body = Problem), (status = 422, body = Problem))
)]
pub async fn create_root(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    Json(req): Json<CreateRoot>,
) -> AppResult<(StatusCode, Json<RootDto>)> {
    let name = check_name(&req.name)?;
    let path = check_path(&state, &req.path)?;
    let excluded = check_excluded(&req.excluded_paths)?;
    if req.writable {
        check_writable(&path)?;
    }
    let mount_path = path.to_string_lossy().into_owned();
    if roots::list(state.db())
        .await?
        .iter()
        .any(|r| r.mount_path == mount_path)
    {
        return Err(AppError::Conflict(
            "this directory has already been added".into(),
        ));
    }
    let id = Uuid::now_v7();
    roots::insert(
        state.db(),
        &NewRoot {
            id,
            name: &name,
            mount_path: &mount_path,
            writable: req.writable,
            scan_enabled: req.scan_enabled,
            watch_enabled: req.watch_enabled,
            excluded_paths: &excluded,
            now: OffsetDateTime::now_utc(),
        },
    )
    .await?;
    let root = load_root(&state, id).await?;
    watcher::reload(&state).await;
    Ok((
        StatusCode::CREATED,
        Json(root_dto(&state, root, RootCounts::default())),
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateRoot {
    pub name: Option<String>,
    /// New path (e.g. after remounting a disk). Files stay valid thanks to `rel_path`.
    pub path: Option<String>,
    pub writable: Option<bool>,
    pub active: Option<bool>,
    pub scan_enabled: Option<bool>,
    pub watch_enabled: Option<bool>,
    /// New list of excluded folders (whole, replaces the current one).
    pub excluded_paths: Option<Vec<String>>,
}

/// Root edit.
#[utoipa::path(
    put,
    path = "/admin/roots/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateRoot,
    responses((status = 200, body = RootDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn update_root(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    UrlPath(id): UrlPath<Uuid>,
    Json(req): Json<UpdateRoot>,
) -> AppResult<Json<RootDto>> {
    let mut root = load_root(&state, id).await?;
    if let Some(name) = &req.name {
        root.name = check_name(name)?;
    }
    if let Some(path) = &req.path {
        root.mount_path = check_path(&state, path)?.to_string_lossy().into_owned();
    }
    if let Some(writable) = req.writable {
        if writable && !root.writable {
            check_writable(Path::new(&root.mount_path))?;
        }
        root.writable = writable;
    }
    root.active = req.active.unwrap_or(root.active);
    root.scan_enabled = req.scan_enabled.unwrap_or(root.scan_enabled);
    root.watch_enabled = req.watch_enabled.unwrap_or(root.watch_enabled);
    if let Some(list) = &req.excluded_paths {
        root.excluded_paths = sqlx::types::Json(check_excluded(list)?);
    }
    root.updated_at = OffsetDateTime::now_utc();
    roots::update(state.db(), &root).await?;
    let counts = counts_for(&state)
        .await?
        .get(&id)
        .copied()
        .unwrap_or_default();
    watcher::reload(&state).await;
    Ok(Json(root_dto(&state, root, counts)))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeleteQuery {
    /// `true` = full delete (only a root without files). Otherwise just deactivation.
    #[serde(default)]
    pub permanent: bool,
}

/// Removes a root: deactivation (files show as unavailable, nothing is deleted).
/// Full delete only for a root without files.
#[utoipa::path(
    delete,
    path = "/admin/roots/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), DeleteQuery),
    responses((status = 204), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn delete_root(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    UrlPath(id): UrlPath<Uuid>,
    Query(q): Query<DeleteQuery>,
) -> AppResult<StatusCode> {
    let mut root = load_root(&state, id).await?;
    if q.permanent {
        if roots::has_files(state.db(), id).await? {
            return Err(AppError::Conflict(
                "root has files in the library; it can only be deactivated".into(),
            ));
        }
        roots::delete(state.db(), id).await?;
    } else {
        root.active = false;
        root.updated_at = OffsetDateTime::now_utc();
        roots::update(state.db(), &root).await?;
    }
    watcher::reload(&state).await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct BrowseQuery {
    /// Relative path with the `/` separator. Empty = root.
    #[serde(default)]
    pub path: String,
    /// Which files to list: `video` (default) or `tracks` (subtitles and audio to attach).
    #[serde(default)]
    #[param(inline)]
    pub files: BrowseFiles,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BrowseFiles {
    #[default]
    Video,
    Tracks,
}

#[derive(Debug, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Dir,
    File,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BrowseEntry {
    pub name: String,
    /// Relative path in the root.
    pub rel_path: String,
    pub kind: EntryKind,
    pub size: Option<u64>,
    /// The file is already in the library.
    pub in_library: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct BrowseResponse {
    pub path: String,
    /// Parent directory (`null` in the root).
    pub parent: Option<String>,
    pub entries: Vec<BrowseEntry>,
}

fn path_error(e: PathError) -> AppError {
    match e {
        PathError::NotFound => AppError::NotFound,
        PathError::RootUnavailable => AppError::Unavailable(e.to_string()),
        _ => AppError::field("path", e.to_string()),
    }
}

fn parent_of(rel: &str) -> Option<String> {
    if rel.is_empty() {
        return None;
    }
    Some(
        rel.rsplit_once('/')
            .map_or(String::new(), |(p, _)| p.to_owned()),
    )
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('$')
}

/// Directories and video files (or subtitles and audio) in a root (`in_library` for already added videos
/// to the library).
#[utoipa::path(
    get,
    path = "/admin/roots/{id}/browse",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), BrowseQuery),
    responses((status = 200, body = BrowseResponse), (status = 404, body = Problem))
)]
pub async fn browse_root(
    State(state): State<AppState>,
    _admin: Allowed<perm::StorageBrowse>,
    UrlPath(id): UrlPath<Uuid>,
    Query(q): Query<BrowseQuery>,
) -> AppResult<Json<BrowseResponse>> {
    let root = load_root(&state, id).await?;
    let rel = split_rel_path(&q.path).map_err(path_error)?.join("/");
    let dir = resolve_in_root(Path::new(&root.mount_path), &rel).map_err(path_error)?;
    let canonical_root = Path::new(&root.mount_path)
        .canonicalize()
        .map_err(|_| AppError::NotFound)?;
    if !dir.is_dir() {
        return Err(AppError::field("path", "path is not a directory"));
    }
    let in_library: HashSet<String> = roots::library_paths_under(state.db(), id, &rel)
        .await?
        .into_iter()
        .collect();

    let mut entries = Vec::new();
    let mut read = tokio::fs::read_dir(&dir)
        .await
        .map_err(|_| AppError::field("path", "directory cannot be read"))?;
    while let Ok(Some(entry)) = read.next_entry().await {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if is_hidden(&name) {
            continue;
        }
        // metadata through a symlink; symlinks out of the root are not shown
        let Ok(target) = entry.path().canonicalize() else {
            continue;
        };
        if !target.starts_with(&canonical_root) {
            continue;
        }
        let Some(rel_path) = to_rel_path(&canonical_root, &dir.join(&name)) else {
            continue;
        };
        let Ok(meta) = tokio::fs::metadata(&target).await else {
            continue;
        };
        if meta.is_dir() {
            entries.push(BrowseEntry {
                name,
                rel_path,
                kind: EntryKind::Dir,
                size: None,
                in_library: false,
            });
        } else {
            let listed = match q.files {
                BrowseFiles::Video => crate::services::scan::is_video(&name),
                BrowseFiles::Tracks => crate::routes::admin_sources::codec_for(&name).is_some(),
            };
            if listed {
                let in_library = in_library.contains(&rel_path);
                entries.push(BrowseEntry {
                    name,
                    rel_path,
                    kind: EntryKind::File,
                    size: Some(meta.len()),
                    in_library,
                });
            }
        }
    }
    entries.sort_by(|a, b| {
        matches!(b.kind, EntryKind::Dir)
            .cmp(&matches!(a.kind, EntryKind::Dir))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(Json(BrowseResponse {
        parent: parent_of(&rel),
        path: rel,
        entries,
    }))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SystemDir {
    pub name: String,
    /// Relative path under `KINOVNA_MEDIA_BASE`.
    pub path: String,
    /// Absolute path for `POST /admin/roots`.
    pub absolute: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SystemBrowseResponse {
    pub path: String,
    pub absolute: String,
    pub parent: Option<String>,
    pub dirs: Vec<SystemDir>,
}

/// Directories under `KINOVNA_MEDIA_BASE` for selecting a new root.
#[utoipa::path(
    get,
    path = "/admin/system/browse",
    tag = TAG,
    security(("bearer" = [])),
    params(BrowseQuery),
    responses((status = 200, body = SystemBrowseResponse), (status = 404, body = Problem))
)]
pub async fn browse_system(
    State(state): State<AppState>,
    _admin: Allowed<perm::Storage>,
    Query(q): Query<BrowseQuery>,
) -> AppResult<Json<SystemBrowseResponse>> {
    let base = &state.config().media_base;
    let rel = split_rel_path(&q.path).map_err(path_error)?.join("/");
    let dir = resolve_in_root(base, &rel).map_err(path_error)?;
    let canonical_base = base
        .canonicalize()
        .map_err(|_| AppError::Unavailable("KINOVNA_MEDIA_BASE does not exist".into()))?;
    let mut dirs = Vec::new();
    let mut read = tokio::fs::read_dir(&dir)
        .await
        .map_err(|_| AppError::field("path", "directory cannot be read"))?;
    while let Ok(Some(entry)) = read.next_entry().await {
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Ok(target) = entry.path().canonicalize() else {
            continue;
        };
        if is_hidden(&name) || !target.starts_with(&canonical_base) || !target.is_dir() {
            continue;
        }
        let Some(path) = to_rel_path(&canonical_base, &dir.join(&name)) else {
            continue;
        };
        dirs.push(SystemDir {
            name,
            path,
            absolute: target.to_string_lossy().into_owned(),
        });
    }
    dirs.sort_by_key(|d| d.name.to_lowercase());
    Ok(Json(SystemBrowseResponse {
        parent: parent_of(&rel),
        absolute: dir.to_string_lossy().into_owned(),
        path: rel,
        dirs,
    }))
}
