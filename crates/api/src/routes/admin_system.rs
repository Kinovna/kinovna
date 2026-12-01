//! System information for the admin UI.

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Query, State};
use kinovna_db::stats;
use kinovna_domain::permissions::keys;
use serde::Deserialize;
use serde_json::Value;
use utoipa::IntoParams;
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::AppResult;
use crate::routes::items::{ItemSummaryDto, summaries};
use crate::state::AppState;

pub const TAG: &str = "admin-system";

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LogsQuery {
    /// Number of records (1–2000, default 200).
    pub limit: Option<usize>,
}

/// Latest log records (JSON objects, newest first).
#[utoipa::path(
    get,
    path = "/admin/system/logs",
    tag = TAG,
    security(("bearer" = [])),
    params(LogsQuery),
    responses((status = 200, body = Vec<Object>))
)]
pub async fn logs(
    State(state): State<AppState>,
    _admin: Allowed<perm::SystemLogs>,
    Query(q): Query<LogsQuery>,
) -> Json<Vec<Value>> {
    Json(
        state
            .telemetry()
            .recent(q.limit.unwrap_or(200).clamp(1, 2000)),
    )
}

/// How long after the last progress report playback is considered ended.
const NOW_PLAYING_WINDOW: time::Duration = time::Duration::seconds(75);
/// How many of the most recently added titles the overview shows.
const RECENT_LIMIT: u32 = 12;

/// Title being watched right now.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct NowPlayingDto {
    pub username: String,
    pub item: ItemSummaryDto,
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    /// `direct` (file directly) or `hls` (the server remuxes, possibly converts audio).
    pub delivery: String,
    /// Device (HLS only, where the server knows it).
    pub device: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: time::OffsetDateTime,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct ResolutionCountDto {
    /// `2160p`, `1080p`…, `null` = unknown.
    pub resolution: Option<String>,
    pub files: i64,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct LibraryStatsDto {
    pub movies: i64,
    pub series: i64,
    pub episodes: i64,
    /// Versions (files and links).
    pub files: i64,
    /// Bytes of all versions.
    pub total_size: i64,
    pub hdr_files: i64,
    /// Versions from external links.
    pub remote_files: i64,
    /// Versions whose file is missing or unavailable.
    pub missing_files: i64,
    pub by_resolution: Vec<ResolutionCountDto>,
}

/// Server overview: who is watching what, the library in numbers, what awaits attention.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct OverviewDto {
    pub version: &'static str,
    pub now_playing: Vec<NowPlayingDto>,
    /// Running HLS sessions (conversion for devices).
    pub hls_sessions: usize,
    pub library: LibraryStatsDto,
    pub users: i64,
    /// Users who watched something in the last 7 days.
    pub active_users_week: i64,
    /// Findings awaiting approval.
    pub pending: i64,
    /// Jobs that failed in the last 24 h.
    pub failed_jobs_day: i64,
    pub running_jobs: i64,
    pub recently_added: Vec<ItemSummaryDto>,
}

/// Server overview for administration.
#[utoipa::path(
    get,
    path = "/admin/overview",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = OverviewDto))
)]
pub async fn overview(
    State(state): State<AppState>,
    admin: Allowed<perm::Overview>,
) -> AppResult<Json<OverviewDto>> {
    let user_id = admin.0.user_id;
    let now = time::OffsetDateTime::now_utc();
    let db = state.db();
    let (library, resolutions, playing, week, day, recent) = tokio::try_join!(
        stats::library(db),
        stats::files_by_resolution(db),
        stats::now_playing(db, now - NOW_PLAYING_WINDOW),
        stats::activity(db, now - time::Duration::days(7)),
        stats::activity(db, now - time::Duration::days(1)),
        stats::recently_added(db, RECENT_LIMIT),
    )?;

    // HLS sessions by user and file (delivery method and device)
    let sessions: Vec<_> = state
        .hls()
        .ids()
        .into_iter()
        .filter_map(|id| state.hls().get(id))
        .collect();
    let mut item_ids: Vec<Uuid> = playing.iter().map(|p| p.media_item_id).collect();
    item_ids.extend(recent.iter().copied());
    let rows = kinovna_db::items::get_many(db, &item_ids).await?;
    let mut summaries_by_id: HashMap<Uuid, ItemSummaryDto> = summaries(&state, rows, user_id)
        .await?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let mut now_playing = Vec::new();
    for p in &playing {
        let Some(item) = summaries_by_id.get(&p.media_item_id) else {
            continue;
        };
        let session = sessions
            .iter()
            .find(|s| s.user_id == p.user_id && Some(s.file_id) == p.media_file_id);
        let device = match session {
            Some(s) => kinovna_db::devices::get(db, s.device_id)
                .await?
                .map(|d| d.name),
            None => None,
        };
        now_playing.push(NowPlayingDto {
            username: p.username.clone(),
            item: item.clone(),
            position_ms: p.position_ms,
            duration_ms: p.duration_ms,
            delivery: if session.is_some() { "hls" } else { "direct" }.into(),
            device,
            updated_at: p.updated_at,
        });
    }
    let recently_added = recent
        .iter()
        .filter_map(|id| summaries_by_id.remove(id))
        .collect();
    Ok(Json(OverviewDto {
        version: env!("CARGO_PKG_VERSION"),
        now_playing,
        hls_sessions: sessions.len(),
        library: LibraryStatsDto {
            movies: library.movies,
            series: library.series,
            episodes: library.episodes,
            files: library.files,
            total_size: library.total_size,
            hdr_files: library.hdr_files,
            remote_files: library.remote_files,
            missing_files: library.missing_files,
            by_resolution: resolutions
                .into_iter()
                .map(|(resolution, files)| ResolutionCountDto { resolution, files })
                .collect(),
        },
        users: week.users,
        active_users_week: week.active_users,
        pending: day.pending,
        failed_jobs_day: day.failed_jobs,
        running_jobs: day.running_jobs,
        recently_added,
    }))
}

/// Failed job with the title it concerns.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct FailedJobDto {
    pub id: Uuid,
    /// `refresh_metadata`, `gen_audio`… (the name is translated by the UI).
    pub kind: String,
    pub error: Option<String>,
    pub attempts: i32,
    #[serde(with = "time::serde::rfc3339")]
    pub failed_at: time::OffsetDateTime,
    /// Title from the job (if it concerns a title and the title still exists).
    pub item: Option<ItemSummaryDto>,
}

/// Missing or unavailable version.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct UnavailableFileDto {
    pub id: Uuid,
    /// `missing` (the file is not on disk), `unreachable` (the source does not respond).
    pub status: String,
    /// `local`, `http`
    pub source_kind: String,
    /// Storage root and path in it (nothing for links, the address may contain credentials).
    pub root: Option<String>,
    pub path: Option<String>,
    pub label: Option<String>,
    pub item: Option<ItemSummaryDto>,
}

/// What needs attention on the overview: failed jobs in 24 h and unavailable versions.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct AttentionDto {
    pub failed_jobs: Vec<FailedJobDto>,
    pub unavailable_files: Vec<UnavailableFileDto>,
}

/// Most records in each list.
const ATTENTION_LIMIT: u32 = 200;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AttentionQuery {
    /// Only unavailable versions from this storage (link from the storage card).
    pub root: Option<Uuid>,
}

/// Details of the overview's alerts (failed jobs in 24 h, missing versions) with titles.
#[utoipa::path(
    get,
    path = "/admin/overview/attention",
    tag = TAG,
    params(AttentionQuery),
    security(("bearer" = [])),
    responses((status = 200, body = AttentionDto))
)]
pub async fn attention(
    State(state): State<AppState>,
    admin: Allowed<perm::Attention>,
    Query(q): Query<AttentionQuery>,
) -> AppResult<Json<AttentionDto>> {
    let db = state.db();
    let since = time::OffsetDateTime::now_utc() - time::Duration::days(1);
    let overview = admin.0.can_any(&[keys::SYSTEM_OVERVIEW, keys::SYSTEM_INFO]);
    let (jobs, files) = tokio::try_join!(
        async {
            if overview {
                stats::failed_jobs(db, since, ATTENTION_LIMIT).await
            } else {
                Ok(Vec::new())
            }
        },
        stats::unavailable_files(db, q.root, ATTENTION_LIMIT),
    )?;
    let job_item = |j: &stats::FailedJob| {
        j.payload
            .0
            .get("item_id")
            .and_then(|v| v.as_str())
            .and_then(|v| v.parse::<Uuid>().ok())
    };
    let mut ids: Vec<Uuid> = jobs.iter().filter_map(job_item).collect();
    ids.extend(files.iter().map(|f| f.media_item_id));
    ids.sort();
    ids.dedup();
    let rows = kinovna_db::items::get_many(db, &ids).await?;
    let items: HashMap<Uuid, ItemSummaryDto> = summaries(&state, rows, admin.0.user_id)
        .await?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    Ok(Json(AttentionDto {
        failed_jobs: jobs
            .iter()
            .map(|j| FailedJobDto {
                id: j.id,
                kind: j.kind.clone(),
                error: j.error.clone(),
                attempts: j.attempts,
                failed_at: j.updated_at,
                item: job_item(j).and_then(|id| items.get(&id).cloned()),
            })
            .collect(),
        unavailable_files: files
            .into_iter()
            .map(|f| UnavailableFileDto {
                id: f.id,
                status: f.status,
                path: (f.source_kind == "local").then_some(f.rel_path).flatten(),
                source_kind: f.source_kind,
                root: f.root_name,
                label: f.label,
                item: items.get(&f.media_item_id).cloned(),
            })
            .collect(),
    }))
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct DatabaseInfo {
    pub ok: bool,
    pub version: Option<String>,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct PathInfo {
    pub path: String,
    pub disk: Option<crate::routes::admin_roots::DiskSpace>,
}

#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub struct SystemInfo {
    pub version: &'static str,
    pub database: DatabaseInfo,
    /// ffmpeg, ffprobe, MediaInfo.
    pub tools: Vec<crate::services::checks::CheckItem>,
    pub data_dir: PathInfo,
    pub media_base: PathInfo,
}

fn path_info(path: &std::path::Path) -> PathInfo {
    PathInfo {
        path: path.to_string_lossy().into_owned(),
        disk: crate::routes::admin_roots::disk_space(path),
    }
}

/// Server and tool versions, DB state, disk space.
#[utoipa::path(
    get,
    path = "/admin/system/info",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = SystemInfo))
)]
pub async fn info(
    State(state): State<AppState>,
    _admin: Allowed<perm::SystemInfo>,
) -> Json<SystemInfo> {
    let paths = state.tools();
    let (db, tools) = tokio::join!(
        kinovna_db::ping(state.db()),
        crate::services::checks::check_tools(&paths)
    );
    Json(SystemInfo {
        version: env!("CARGO_PKG_VERSION"),
        database: DatabaseInfo {
            ok: db.is_ok(),
            version: db.ok(),
        },
        tools,
        data_dir: path_info(&state.config().data_dir),
        media_base: path_info(&state.config().media_base),
    })
}
