//! Optional root scan and a queue of findings awaiting approval (server spec 5.5.5, 5.17).
//! Approving a finding goes through the same flow as manual adding (analyze/commit).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use kinovna_db::files as db_files;
use kinovna_db::pending::{self, PendingRow};
use kinovna_db::{items, roots};
use kinovna_extensions::parser::ParsedName;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::admin_items::TmdbCandidate;
use crate::routes::admin_roots::load_root;
use crate::routes::admin_sources::ParsedDto;
use crate::services::scan::{self, ScanStatus};
use crate::state::AppState;

pub const TAG: &str = "admin-scan";

/// Starts a root scan in the background. Adds nothing to the library, findings go to the approval queue.
#[utoipa::path(
    post,
    path = "/admin/roots/{id}/scan",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses(
        (status = 202, body = ScanStatus),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "Scan is already running or the root is inactive")
    )
)]
pub async fn start_scan(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryPending>,
    Path(id): Path<Uuid>,
) -> AppResult<(StatusCode, Json<ScanStatus>)> {
    let root = load_root(&state, id).await?;
    Ok((StatusCode::ACCEPTED, Json(scan::start(&state, root)?)))
}

/// State of the last root scan (since the server started).
#[utoipa::path(
    get,
    path = "/admin/roots/{id}/scan",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = ScanStatus), (status = 404, body = Problem, description = "No scan since the server started"))
)]
pub async fn scan_status(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryPending>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ScanStatus>> {
    state.scans().get(id).map(Json).ok_or(AppError::NotFound)
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PendingQuery {
    pub root_id: Option<Uuid>,
    /// Including rejected findings.
    #[serde(default)]
    pub dismissed: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PendingDto {
    pub id: Uuid,
    pub root_id: Uuid,
    pub root_name: String,
    pub rel_path: String,
    /// Full path on the server (`/data/media/Movies/…`).
    pub full_path: String,
    pub file_name: String,
    pub size: i64,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub detected_at: OffsetDateTime,
    pub parsed: Option<ParsedDto>,
    /// Suggested title from TMDB (`existing_item_id` if already in the library).
    pub suggestion: Option<TmdbCandidate>,
    pub dismissed: bool,
    /// Library file that was most likely moved here (same size and `quick_hash`, the original
    /// path no longer exists). Confirmation = `POST /admin/files/{file_id}/relink`.
    pub moved_file: Option<MovedFileDto>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MovedFileDto {
    pub file_id: Uuid,
    pub item_id: Uuid,
    pub item_title: String,
    /// Original path in the root.
    pub old_path: Option<String>,
}

fn pending_dto(
    row: PendingRow,
    roots: &HashMap<Uuid, (String, String)>,
    moved: &HashMap<Uuid, MovedFileDto>,
) -> PendingDto {
    let (root_name, mount) = roots.get(&row.root_id).cloned().unwrap_or_default();
    let parsed = row
        .parsed
        .and_then(|p| serde_json::from_value::<ParsedName>(p.0).ok())
        .map(ParsedDto::from);
    PendingDto {
        file_name: row
            .rel_path
            .rsplit('/')
            .next()
            .unwrap_or(&row.rel_path)
            .to_owned(),
        full_path: crate::services::sources::full_path(&mount, &row.rel_path),
        root_name,
        suggestion: row
            .suggested_tmdb
            .and_then(|s| serde_json::from_value(s.0).ok()),
        id: row.id,
        root_id: row.root_id,
        rel_path: row.rel_path,
        size: row.size,
        detected_at: row.detected_at,
        parsed,
        dismissed: row.dismissed,
        moved_file: row.moved_file_id.and_then(|id| moved.get(&id).cloned()),
    }
}

/// Moved files that findings refer to (with the title name).
async fn moved_files(
    state: &AppState,
    rows: &[PendingRow],
) -> AppResult<HashMap<Uuid, MovedFileDto>> {
    let mut files = Vec::new();
    for id in rows.iter().filter_map(|r| r.moved_file_id) {
        if let Some(file) = db_files::file(state.db(), id).await? {
            files.push(file);
        }
    }
    let item_ids: Vec<Uuid> = files.iter().map(|f| f.media_item_id).collect();
    let titles: HashMap<Uuid, String> = items::get_many(state.db(), &item_ids)
        .await?
        .into_iter()
        .map(|i| (i.id, i.title))
        .collect();
    Ok(files
        .into_iter()
        .map(|f| {
            let dto = MovedFileDto {
                file_id: f.id,
                item_id: f.media_item_id,
                item_title: titles.get(&f.media_item_id).cloned().unwrap_or_default(),
                old_path: f.rel_path,
            };
            (f.id, dto)
        })
        .collect())
}

/// Scan findings that are not in the library yet.
#[utoipa::path(
    get,
    path = "/admin/pending",
    tag = TAG,
    security(("bearer" = [])),
    params(PendingQuery),
    responses((status = 200, body = Vec<PendingDto>))
)]
pub async fn list_pending(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryPending>,
    Query(q): Query<PendingQuery>,
) -> AppResult<Json<Vec<PendingDto>>> {
    let roots: HashMap<Uuid, (String, String)> = roots::list(state.db())
        .await?
        .into_iter()
        .map(|r| (r.id, (r.name, r.mount_path)))
        .collect();
    let rows = pending::list(state.db(), q.root_id, q.dismissed).await?;
    let moved = moved_files(&state, &rows).await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| pending_dto(r, &roots, &moved))
            .collect(),
    ))
}

async fn set_dismissed(state: &AppState, id: Uuid, dismissed: bool) -> AppResult<StatusCode> {
    if pending::set_dismissed(state.db(), id, dismissed).await? {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(AppError::NotFound)
    }
}

/// Rejects a finding. The next scan will not offer it again.
#[utoipa::path(
    post,
    path = "/admin/pending/{id}/dismiss",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn dismiss(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryPending>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    set_dismissed(&state, id, true).await
}

/// Returns a rejected finding to the queue.
#[utoipa::path(
    post,
    path = "/admin/pending/{id}/restore",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn restore(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryPending>,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    set_dismissed(&state, id, false).await
}
