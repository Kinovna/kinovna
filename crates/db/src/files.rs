//! Reading and editing stored files (versions), manual track edits and external tracks.

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{AssertSqlSafe, FromRow, MySqlConnection, MySqlExecutor, QueryBuilder};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::media::{StreamRow, Summary, insert_streams};

#[derive(Debug, Clone, FromRow)]
pub struct FileRow {
    pub id: Uuid,
    pub media_item_id: Uuid,
    pub source_kind: String,
    pub root_id: Option<Uuid>,
    pub rel_path: Option<String>,
    pub url: Option<String>,
    pub http_headers: Option<Vec<u8>>,
    pub delivery_mode: String,
    pub supports_range: bool,
    pub source_config: Option<Json<Value>>,
    pub etag: Option<String>,
    pub transform_id: Option<String>,
    pub transform_config: Option<Vec<u8>>,
    pub transform_rule_id: Option<Uuid>,
    pub label: Option<String>,
    pub size: Option<i64>,
    pub plain_size: Option<i64>,
    pub mtime: Option<OffsetDateTime>,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub status: String,
    pub added_at: OffsetDateTime,
    #[sqlx(flatten)]
    pub summary: Summary,
}

const FILE_SELECT: &str = "SELECT id, media_item_id, source_kind, root_id, rel_path, url, http_headers, delivery_mode,
    supports_range, source_config, etag, transform_id, transform_config, transform_rule_id, label, size, plain_size, mtime, container,
    duration_ms, bitrate, status, added_at, resolution_class, video_codec, hdr_formats, dv_profile, best_audio,
    has_atmos, has_dtsx, has_lossless_audio, audio_languages, subtitle_languages, chapters_count FROM media_files";

/// Moves a file (version) to another item (movie or episode).
pub async fn set_item(db: impl MySqlExecutor<'_>, id: Uuid, item_id: Uuid) -> sqlx::Result<()> {
    sqlx::query("UPDATE media_files SET media_item_id = ? WHERE id = ?")
        .bind(item_id)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn file(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<FileRow>> {
    sqlx::query_as(AssertSqlSafe(format!("{FILE_SELECT} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Item versions (sorted by resolution descending, then by date added).
pub async fn files_of_items(
    db: impl MySqlExecutor<'_>,
    item_ids: &[Uuid],
) -> sqlx::Result<Vec<FileRow>> {
    if item_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(FILE_SELECT);
    q.push(" WHERE media_item_id IN (");
    let mut sep = q.separated(", ");
    for id in item_ids {
        sep.push_bind(*id);
    }
    q.push(") ORDER BY FIELD(resolution_class, '4320p', '2160p', '1440p', '1080p', '720p', 'sd'), added_at");
    q.build_query_as().fetch_all(db).await
}

/// File in a root by path (duplicate check).
pub async fn find_local(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    rel_path: &str,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar("SELECT id FROM media_files WHERE root_id = ? AND rel_path = ?")
        .bind(root_id)
        .bind(rel_path)
        .fetch_optional(db)
        .await
}

/// Saves the editable source fields (item, label, delivery, URL, headers, transforms).
pub async fn update_file(db: impl MySqlExecutor<'_>, f: &FileRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_files SET media_item_id = ?, label = ?, delivery_mode = ?, http_headers = ?, url = ?,
           transform_id = ?, transform_config = ?, transform_rule_id = ? WHERE id = ?",
    )
    .bind(f.media_item_id)
    .bind(&f.label)
    .bind(&f.delivery_mode)
    .bind(&f.http_headers)
    .bind(&f.url)
    .bind(&f.transform_id)
    .bind(&f.transform_config)
    .bind(f.transform_rule_id)
    .bind(f.id)
    .execute(db)
    .await?;
    Ok(())
}

/// Result of a new analysis (re-analysis, transform change).
pub struct AnalysisUpdate<'a> {
    pub size: Option<i64>,
    pub plain_size: Option<i64>,
    pub supports_range: bool,
    pub etag: Option<&'a str>,
    pub mtime: Option<OffsetDateTime>,
    pub quick_hash: Option<&'a [u8]>,
    pub container: Option<&'a str>,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub probe: &'a Value,
    pub mediainfo: Option<&'a Value>,
    pub now: OffsetDateTime,
}

pub async fn update_analysis(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    a: &AnalysisUpdate<'_>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_files SET size = ?, plain_size = ?, supports_range = ?, etag = ?, mtime = ?, quick_hash = ?, container = ?,
           duration_ms = ?, bitrate = ?, probe = ?, mediainfo = ?, analyzed_at = ?, status = 'ok' WHERE id = ?",
    )
    .bind(a.size)
    .bind(a.plain_size)
    .bind(a.supports_range)
    .bind(a.etag)
    .bind(a.mtime)
    .bind(a.quick_hash)
    .bind(a.container)
    .bind(a.duration_ms)
    .bind(a.bitrate)
    .bind(Json(a.probe))
    .bind(a.mediainfo.map(Json))
    .bind(a.now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn update_summary(db: impl MySqlExecutor<'_>, id: Uuid, s: &Summary) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_files SET resolution_class = ?, video_codec = ?, hdr_formats = ?, dv_profile = ?, best_audio = ?,
           has_atmos = ?, has_dtsx = ?, has_lossless_audio = ?, audio_languages = ?, subtitle_languages = ?,
           chapters_count = ? WHERE id = ?",
    )
    .bind(&s.resolution_class)
    .bind(&s.video_codec)
    .bind(&s.hdr_formats)
    .bind(s.dv_profile)
    .bind(&s.best_audio)
    .bind(s.has_atmos)
    .bind(s.has_dtsx)
    .bind(s.has_lossless_audio)
    .bind(&s.audio_languages)
    .bind(&s.subtitle_languages)
    .bind(s.chapters_count)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete_file(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM media_files WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Re-analysis: tracks with the same index keep their ID (manual edits in `stream_overrides`
/// reference them), new tracks are inserted and vanished ones deleted.
pub async fn upsert_streams(
    db: &mut MySqlConnection,
    media_file_id: Uuid,
    streams: &[StreamRow],
) -> sqlx::Result<()> {
    let existing: Vec<(Uuid, i32)> =
        sqlx::query_as("SELECT id, stream_index FROM media_streams WHERE media_file_id = ?")
            .bind(media_file_id)
            .fetch_all(&mut *db)
            .await?;
    for (id, index) in &existing {
        if !streams.iter().any(|s| s.stream_index == *index) {
            sqlx::query("DELETE FROM media_streams WHERE id = ?")
                .bind(id)
                .execute(&mut *db)
                .await?;
        }
    }
    let mut new = Vec::new();
    for s in streams {
        match existing.iter().find(|(_, idx)| *idx == s.stream_index) {
            Some((id, _)) => update_stream(&mut *db, *id, s).await?,
            None => new.push(s.clone()),
        }
    }
    insert_streams(db, media_file_id, &new).await
}

async fn update_stream(db: &mut MySqlConnection, id: Uuid, s: &StreamRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_streams SET type = ?, codec = ?, codec_commercial = ?, profile = ?, level = ?, bitrate = ?,
           language = ?, title = ?, is_default = ?, is_forced = ?, width = ?, height = ?, frame_rate = ?, is_vfr = ?,
           bit_depth = ?, chroma = ?, scan_type = ?, color_primaries = ?, color_transfer = ?, color_matrix = ?,
           hdr_formats = ?, dv_profile = ?, dv_level = ?, dv_bl_compat = ?, dv_has_el = ?, mastering_display = ?,
           max_cll = ?, max_fall = ?, channels = ?, channel_layout = ?, sample_rate = ?, audio_bit_depth = ?,
           is_lossless = ?, `spatial` = ?, is_commentary = ?, is_text = ?, is_sdh = ?, element_count = ? WHERE id = ?",
    )
    .bind(&s.kind)
    .bind(&s.codec)
    .bind(&s.codec_commercial)
    .bind(&s.profile)
    .bind(&s.level)
    .bind(s.bitrate)
    .bind(&s.language)
    .bind(&s.title)
    .bind(s.is_default)
    .bind(s.is_forced)
    .bind(s.width)
    .bind(s.height)
    .bind(s.frame_rate)
    .bind(s.is_vfr)
    .bind(s.bit_depth)
    .bind(&s.chroma)
    .bind(&s.scan_type)
    .bind(&s.color_primaries)
    .bind(&s.color_transfer)
    .bind(&s.color_matrix)
    .bind(&s.hdr_formats)
    .bind(s.dv_profile)
    .bind(s.dv_level)
    .bind(s.dv_bl_compat)
    .bind(s.dv_has_el)
    .bind(&s.mastering_display)
    .bind(s.max_cll)
    .bind(s.max_fall)
    .bind(s.channels)
    .bind(&s.channel_layout)
    .bind(s.sample_rate)
    .bind(s.audio_bit_depth)
    .bind(s.is_lossless)
    .bind(&s.spatial)
    .bind(s.is_commentary)
    .bind(s.is_text)
    .bind(s.is_sdh)
    .bind(s.element_count)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Tracks of multiple files at once.
pub async fn streams_of_files(
    db: impl MySqlExecutor<'_>,
    file_ids: &[Uuid],
) -> sqlx::Result<Vec<StreamRow>> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT id, media_file_id, stream_index, type, codec, codec_commercial, profile, level, bitrate, language, title,
           is_default, is_forced, width, height, frame_rate, is_vfr, bit_depth, chroma, scan_type, color_primaries,
           color_transfer, color_matrix, hdr_formats, dv_profile, dv_level, dv_bl_compat, dv_has_el, mastering_display,
           max_cll, max_fall, channels, channel_layout, sample_rate, audio_bit_depth, is_lossless, `spatial`,
           is_commentary, is_text, is_sdh, element_count FROM media_streams WHERE media_file_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in file_ids {
        sep.push_bind(*id);
    }
    q.push(") ORDER BY media_file_id, stream_index");
    q.build_query_as().fetch_all(db).await
}

// ---------- manual track edits ----------

/// (media_file_id, stream_index) of the track.
pub async fn stream_location(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<Option<(Uuid, i32)>> {
    sqlx::query_as("SELECT media_file_id, stream_index FROM media_streams WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn set_override(
    db: impl MySqlExecutor<'_>,
    stream_id: Uuid,
    field: &str,
    value: &Value,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO stream_overrides (stream_id, field, value, updated_at) VALUES (?, ?, ?, ?)
         ON DUPLICATE KEY UPDATE value = VALUES(value), updated_at = VALUES(updated_at)",
    )
    .bind(stream_id)
    .bind(field)
    .bind(Json(value))
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete_override(
    db: impl MySqlExecutor<'_>,
    stream_id: Uuid,
    field: &str,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM stream_overrides WHERE stream_id = ? AND field = ?")
        .bind(stream_id)
        .bind(field)
        .execute(db)
        .await?;
    Ok(())
}

/// Track edits of files: (stream_id, field, value).
pub async fn overrides(
    db: impl MySqlExecutor<'_>,
    file_ids: &[Uuid],
) -> sqlx::Result<Vec<(Uuid, String, Json<Value>)>> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(
        "SELECT o.stream_id, o.field, o.value FROM stream_overrides o
         JOIN media_streams s ON s.id = o.stream_id WHERE s.media_file_id IN (",
    );
    let mut sep = q.separated(", ");
    for id in file_ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

// ---------- external tracks ----------

#[derive(Debug, Clone, FromRow)]
pub struct ExternalTrackRow {
    pub id: Uuid,
    pub media_file_id: Uuid,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub source: String,
    /// Extension the subtitles come from (`source = provider`).
    pub provider: Option<String>,
    pub root_id: Option<Uuid>,
    pub path: String,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_forced: bool,
    pub derived_from_stream: Option<i32>,
}

const EXTERNAL_COLUMNS: &str =
    "SELECT id, media_file_id, type, source, provider, root_id, path, codec, language,
    title, is_forced, derived_from_stream FROM external_tracks";

pub async fn external_track(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
) -> sqlx::Result<Option<ExternalTrackRow>> {
    sqlx::query_as(AssertSqlSafe(format!("{EXTERNAL_COLUMNS} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

/// Generated sidecar from audio track `stream_index` (the `gen_audio` job is done).
pub async fn generated_audio(
    db: impl MySqlExecutor<'_>,
    file_id: Uuid,
    stream_index: i32,
) -> sqlx::Result<Option<ExternalTrackRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{EXTERNAL_COLUMNS} WHERE media_file_id = ? AND type = 'audio' AND source = 'generated'
           AND derived_from_stream = ?"
    )))
    .bind(file_id)
    .bind(stream_index)
    .fetch_optional(db)
    .await
}

pub async fn delete_external_track(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    let res = sqlx::query("DELETE FROM external_tracks WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

/// Subtitles the server stored itself (`data_dir`, downloaded or uploaded) – candidates for moving
/// next to the video.
pub async fn server_subtitle_tracks(
    db: impl MySqlExecutor<'_>,
) -> sqlx::Result<Vec<ExternalTrackRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{EXTERNAL_COLUMNS} WHERE root_id IS NULL AND type = 'subtitle' AND source IN ('provider', 'upload')"
    )))
    .fetch_all(db)
    .await
}

/// New location of an external track file (root and relative path, `None` = `data_dir`).
pub async fn set_external_track_location(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    root_id: Option<Uuid>,
    path: &str,
) -> sqlx::Result<()> {
    sqlx::query("UPDATE external_tracks SET root_id = ?, path = ? WHERE id = ?")
        .bind(root_id)
        .bind(path)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn insert_external_track(
    db: impl MySqlExecutor<'_>,
    t: &ExternalTrackRow,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO external_tracks (id, media_file_id, type, source, provider, root_id, path, codec, language, title,
           is_forced, derived_from_stream) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(t.id)
    .bind(t.media_file_id)
    .bind(&t.kind)
    .bind(&t.source)
    .bind(&t.provider)
    .bind(t.root_id)
    .bind(&t.path)
    .bind(&t.codec)
    .bind(&t.language)
    .bind(&t.title)
    .bind(t.is_forced)
    .bind(t.derived_from_stream)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn external_tracks(
    db: impl MySqlExecutor<'_>,
    file_ids: &[Uuid],
) -> sqlx::Result<Vec<ExternalTrackRow>> {
    if file_ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut q = QueryBuilder::new(format!("{EXTERNAL_COLUMNS} WHERE media_file_id IN ("));
    let mut sep = q.separated(", ");
    for id in file_ids {
        sep.push_bind(*id);
    }
    q.push(")");
    q.build_query_as().fetch_all(db).await
}

/// Does another version than `file_id` still use the file `path` in the root (as video or external track)?
pub async fn path_used_elsewhere(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    path: &str,
    file_id: Uuid,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM media_files WHERE root_id = ? AND rel_path = ? AND id <> ?)
             OR EXISTS(SELECT 1 FROM external_tracks
                       WHERE root_id = ? AND path = ? AND media_file_id <> ?)",
    )
    .bind(root_id)
    .bind(path)
    .bind(file_id)
    .bind(root_id)
    .bind(path)
    .bind(file_id)
    .fetch_one(db)
    .await
}

/// All files (availability check).
pub async fn all_ids(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<Uuid>> {
    sqlx::query_scalar("SELECT id FROM media_files ORDER BY added_at")
        .fetch_all(db)
        .await
}

/// Availability check result (server specification 5.17).
pub async fn set_check_result(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    status: &str,
    failed_checks: i32,
    now: OffsetDateTime,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_files SET status = ?, failed_checks = ?, checked_at = ? WHERE id = ?",
    )
    .bind(status)
    .bind(failed_checks)
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Number of consecutive failed checks.
pub async fn failed_checks(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<i32> {
    sqlx::query_scalar("SELECT failed_checks FROM media_files WHERE id = ?")
        .bind(id)
        .fetch_one(db)
        .await
}

/// Local library files of the given size (candidates for move detection).
pub async fn local_with_size(db: impl MySqlExecutor<'_>, size: i64) -> sqlx::Result<Vec<FileRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{FILE_SELECT} WHERE source_kind = 'local' AND size = ? AND quick_hash IS NOT NULL"
    )))
    .bind(size)
    .fetch_all(db)
    .await
}

pub async fn quick_hash(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<Vec<u8>>> {
    sqlx::query_scalar("SELECT quick_hash FROM media_files WHERE id = ?")
        .bind(id)
        .fetch_optional(db)
        .await
        .map(Option::flatten)
}

/// Library file at the given path in a root.
pub async fn at_location(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    rel_path: &str,
) -> sqlx::Result<Option<FileRow>> {
    sqlx::query_as(AssertSqlSafe(format!(
        "{FILE_SELECT} WHERE root_id = ? AND rel_path = ?"
    )))
    .bind(root_id)
    .bind(rel_path)
    .fetch_optional(db)
    .await
}

/// New location of a local file (relink); the status returns to `ok`.
pub async fn set_local_location(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    root_id: Uuid,
    rel_path: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE media_files SET root_id = ?, rel_path = ?, status = 'ok', failed_checks = 0 WHERE id = ?",
    )
    .bind(root_id)
    .bind(rel_path)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// New URL of an HTTP source (relink); the status returns to `ok`.
pub async fn set_url(db: impl MySqlExecutor<'_>, id: Uuid, url: &str) -> sqlx::Result<()> {
    sqlx::query("UPDATE media_files SET url = ?, status = 'ok', failed_checks = 0 WHERE id = ?")
        .bind(url)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Local library files directly in folder `dir` of a root (`""` = the root).
pub async fn local_in_dir(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    dir: &str,
) -> sqlx::Result<Vec<FileRow>> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let escaped = prefix
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    let like = format!("{escaped}%");
    let rows: Vec<FileRow> = sqlx::query_as(AssertSqlSafe(format!(
        "{FILE_SELECT} WHERE root_id = ? AND rel_path LIKE ?"
    )))
    .bind(root_id)
    .bind(like)
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .filter(|f| {
            f.rel_path
                .as_deref()
                .and_then(|p| p.strip_prefix(&prefix))
                .is_some_and(|rest| !rest.contains('/'))
        })
        .collect())
}

/// Date a file was added (for a copy from another server, the date it was added there). `true` = changed.
pub async fn set_added_at(
    db: impl MySqlExecutor<'_>,
    file_id: Uuid,
    at: OffsetDateTime,
) -> sqlx::Result<bool> {
    Ok(
        sqlx::query("UPDATE media_files SET added_at = ? WHERE id = ? AND added_at <> ?")
            .bind(at)
            .bind(file_id)
            .bind(at)
            .execute(db)
            .await?
            .rows_affected()
            > 0,
    )
}

/// Local library file (paging for plugins).
#[derive(Debug, Clone, FromRow)]
pub struct LocalFileRow {
    pub id: Uuid,
    pub media_item_id: Uuid,
    pub root_id: Uuid,
    pub rel_path: String,
    pub label: Option<String>,
}

/// Local library files paged by ID (`root_id` = only in this root).
pub async fn local_page(
    db: impl MySqlExecutor<'_>,
    root_id: Option<Uuid>,
    after: Option<Uuid>,
    limit: u32,
) -> sqlx::Result<Vec<LocalFileRow>> {
    sqlx::query_as(
        "SELECT id, media_item_id, root_id, rel_path, label FROM media_files
         WHERE source_kind = 'local' AND root_id IS NOT NULL AND rel_path IS NOT NULL
           AND (? IS NULL OR root_id = ?) AND (? IS NULL OR id > ?)
         ORDER BY id LIMIT ?",
    )
    .bind(root_id)
    .bind(root_id)
    .bind(after)
    .bind(after)
    .bind(limit)
    .fetch_all(db)
    .await
}
