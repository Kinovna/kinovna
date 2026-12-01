//! Files (versions) and their tracks. Stores the analysis result (server specification 5.6).

use serde_json::Value;
use sqlx::types::Json;
use sqlx::{FromRow, MySqlConnection, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

/// New file including the analysis summary.
#[derive(Debug, Clone)]
pub struct NewFile {
    pub id: Uuid,
    /// When the file was added (for a copy from another server, the date it was added there), `None` = now.
    pub added_at: Option<OffsetDateTime>,
    pub media_item_id: Uuid,
    pub source_kind: String,
    pub root_id: Option<Uuid>,
    pub rel_path: Option<String>,
    pub url: Option<String>,
    /// Encrypted headers.
    pub http_headers: Option<Vec<u8>>,
    pub delivery_mode: String,
    pub supports_range: bool,
    pub source_config: Option<Value>,
    pub etag: Option<String>,
    pub transform_id: Option<String>,
    pub transform_config: Option<Vec<u8>>,
    pub transform_rule_id: Option<Uuid>,
    pub label: Option<String>,
    pub size: Option<i64>,
    pub plain_size: Option<i64>,
    pub mtime: Option<OffsetDateTime>,
    pub quick_hash: Option<Vec<u8>>,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub probe: Value,
    pub mediainfo: Option<Value>,
    pub summary: Summary,
    pub now: OffsetDateTime,
}

/// Denormalized summary (`media_files` columns).
#[derive(Debug, Clone, Default, FromRow)]
pub struct Summary {
    pub resolution_class: Option<String>,
    pub video_codec: Option<String>,
    /// Value for `SET` (`hdr10,dv`).
    pub hdr_formats: Option<String>,
    pub dv_profile: Option<i16>,
    pub best_audio: Option<String>,
    pub has_atmos: bool,
    pub has_dtsx: bool,
    pub has_lossless_audio: bool,
    pub audio_languages: Json<Vec<String>>,
    pub subtitle_languages: Json<Vec<String>>,
    pub chapters_count: i16,
}

/// Normalized track (`media_streams` row).
#[derive(Debug, Clone, Default, FromRow)]
pub struct StreamRow {
    pub id: Uuid,
    pub media_file_id: Uuid,
    pub stream_index: i32,
    #[sqlx(rename = "type")]
    pub kind: String,
    pub codec: String,
    pub codec_commercial: Option<String>,
    pub profile: Option<String>,
    pub level: Option<String>,
    pub bitrate: Option<i64>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub frame_rate: Option<f64>,
    pub is_vfr: Option<bool>,
    pub bit_depth: Option<i16>,
    pub chroma: Option<String>,
    pub scan_type: Option<String>,
    pub color_primaries: Option<String>,
    pub color_transfer: Option<String>,
    pub color_matrix: Option<String>,
    pub hdr_formats: Option<String>,
    pub dv_profile: Option<i16>,
    pub dv_level: Option<i16>,
    pub dv_bl_compat: Option<i16>,
    pub dv_has_el: Option<bool>,
    pub mastering_display: Option<String>,
    pub max_cll: Option<i32>,
    pub max_fall: Option<i32>,
    pub channels: Option<i16>,
    pub channel_layout: Option<String>,
    pub sample_rate: Option<i32>,
    pub audio_bit_depth: Option<i16>,
    pub is_lossless: Option<bool>,
    pub spatial: String,
    pub is_commentary: bool,
    pub is_text: Option<bool>,
    pub is_sdh: bool,
    pub element_count: Option<i32>,
}

pub async fn insert_file(db: &mut MySqlConnection, f: &NewFile) -> sqlx::Result<()> {
    let s = &f.summary;
    sqlx::query(
        "INSERT INTO media_files (id, media_item_id, source_kind, root_id, rel_path, url, http_headers, delivery_mode,
           supports_range, source_config, etag, transform_id, transform_config, transform_rule_id, label, size, plain_size, mtime,
           quick_hash, container, duration_ms, bitrate, probe, mediainfo, analyzed_at, resolution_class, video_codec,
           hdr_formats, dv_profile, best_audio, has_atmos, has_dtsx, has_lossless_audio, audio_languages,
           subtitle_languages, chapters_count, added_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(f.id)
    .bind(f.media_item_id)
    .bind(&f.source_kind)
    .bind(f.root_id)
    .bind(&f.rel_path)
    .bind(&f.url)
    .bind(&f.http_headers)
    .bind(&f.delivery_mode)
    .bind(f.supports_range)
    .bind(f.source_config.as_ref().map(Json))
    .bind(&f.etag)
    .bind(&f.transform_id)
    .bind(&f.transform_config)
    .bind(f.transform_rule_id)
    .bind(&f.label)
    .bind(f.size)
    .bind(f.plain_size)
    .bind(f.mtime)
    .bind(&f.quick_hash)
    .bind(&f.container)
    .bind(f.duration_ms)
    .bind(f.bitrate)
    .bind(Json(&f.probe))
    .bind(f.mediainfo.as_ref().map(Json))
    .bind(f.now)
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
    .bind(f.added_at.unwrap_or(f.now))
    .execute(&mut *db)
    .await?;
    crate::items::refresh_content_added(db, f.media_item_id).await
}

/// Replaces the tracks of a new file.
pub async fn replace_streams(
    db: &mut MySqlConnection,
    media_file_id: Uuid,
    streams: &[StreamRow],
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM media_streams WHERE media_file_id = ?")
        .bind(media_file_id)
        .execute(&mut *db)
        .await?;
    insert_streams(db, media_file_id, streams).await
}

/// Text from a track truncated to the column length: an unexpectedly long value from the analysis (HDR data,
/// track name) must not block adding the file.
fn clip(value: &str, max: usize) -> &str {
    match value.char_indices().nth(max) {
        Some((end, _)) => &value[..end],
        None => value,
    }
}

fn clip_opt(value: &Option<String>, max: usize) -> Option<&str> {
    value.as_deref().map(|v| clip(v, max))
}

pub(crate) async fn insert_streams(
    db: &mut MySqlConnection,
    media_file_id: Uuid,
    streams: &[StreamRow],
) -> sqlx::Result<()> {
    for s in streams {
        sqlx::query(
            "INSERT INTO media_streams (id, media_file_id, stream_index, type, codec, codec_commercial, profile, level,
               bitrate, language, title, is_default, is_forced, width, height, frame_rate, is_vfr, bit_depth, chroma,
               scan_type, color_primaries, color_transfer, color_matrix, hdr_formats, dv_profile, dv_level,
               dv_bl_compat, dv_has_el, mastering_display, max_cll, max_fall, channels, channel_layout, sample_rate,
               audio_bit_depth, is_lossless, `spatial`, is_commentary, is_text, is_sdh, element_count)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?,
               ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(s.id)
        .bind(media_file_id)
        .bind(s.stream_index)
        .bind(&s.kind)
        .bind(clip(&s.codec, 32))
        .bind(clip_opt(&s.codec_commercial, 128))
        .bind(clip_opt(&s.profile, 64))
        .bind(clip_opt(&s.level, 16))
        .bind(s.bitrate)
        .bind(&s.language)
        .bind(clip_opt(&s.title, 256))
        .bind(s.is_default)
        .bind(s.is_forced)
        .bind(s.width)
        .bind(s.height)
        .bind(s.frame_rate)
        .bind(s.is_vfr)
        .bind(s.bit_depth)
        .bind(clip_opt(&s.chroma, 32))
        .bind(&s.scan_type)
        .bind(clip_opt(&s.color_primaries, 16))
        .bind(clip_opt(&s.color_transfer, 16))
        .bind(clip_opt(&s.color_matrix, 16))
        .bind(&s.hdr_formats)
        .bind(s.dv_profile)
        .bind(s.dv_level)
        .bind(s.dv_bl_compat)
        .bind(s.dv_has_el)
        .bind(clip_opt(&s.mastering_display, 1024))
        .bind(s.max_cll)
        .bind(s.max_fall)
        .bind(s.channels)
        .bind(clip_opt(&s.channel_layout, 64))
        .bind(s.sample_rate)
        .bind(s.audio_bit_depth)
        .bind(s.is_lossless)
        .bind(&s.spatial)
        .bind(s.is_commentary)
        .bind(s.is_text)
        .bind(s.is_sdh)
        .bind(s.element_count)
        .execute(&mut *db)
        .await?;
    }
    Ok(())
}

pub async fn streams(
    db: impl MySqlExecutor<'_>,
    media_file_id: Uuid,
) -> sqlx::Result<Vec<StreamRow>> {
    sqlx::query_as(
        "SELECT id, media_file_id, stream_index, type, codec, codec_commercial, profile, level, bitrate, language, title,
           is_default, is_forced, width, height, frame_rate, is_vfr, bit_depth, chroma, scan_type, color_primaries,
           color_transfer, color_matrix, hdr_formats, dv_profile, dv_level, dv_bl_compat, dv_has_el, mastering_display,
           max_cll, max_fall, channels, channel_layout, sample_rate, audio_bit_depth, is_lossless, `spatial`,
           is_commentary, is_text, is_sdh, element_count
         FROM media_streams WHERE media_file_id = ? ORDER BY stream_index",
    )
    .bind(media_file_id)
    .fetch_all(db)
    .await
}

pub async fn summary(
    db: impl MySqlExecutor<'_>,
    media_file_id: Uuid,
) -> sqlx::Result<Option<Summary>> {
    sqlx::query_as(
        "SELECT resolution_class, video_codec, hdr_formats, dv_profile, best_audio, has_atmos, has_dtsx,
           has_lossless_audio, audio_languages, subtitle_languages, chapters_count
         FROM media_files WHERE id = ?",
    )
    .bind(media_file_id)
    .fetch_optional(db)
    .await
}

#[cfg(test)]
mod clip_tests {
    use super::clip;

    #[test]
    fn clips_by_characters() {
        assert_eq!(clip("abc", 5), "abc");
        assert_eq!(clip("abcdef", 3), "abc");
        assert_eq!(clip("čšťžý", 2), "čš");
    }
}
