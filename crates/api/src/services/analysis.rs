//! Source analysis: ffprobe + MediaInfo, normalization and conversion to DB rows (server specification 5.6).

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use kinovna_db::media::{StreamRow, Summary};
use kinovna_domain::range::Span;
use kinovna_domain::settings::keys;
use kinovna_extensions::source::FfmpegInput;
use kinovna_media::analysis::summary::{FileSummary, summarize};
use kinovna_media::analysis::{Analysis, analyze, hdr_set};
use kinovna_media::probe;
use kinovna_media::source::ResolvedSource;
use serde_json::Value;
use sqlx::types::Json;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::state::{AppState, ToolPaths};

pub struct ProbeResult {
    pub analysis: Analysis,
    pub summary: FileSummary,
    pub ffprobe: Value,
    pub mediainfo: Option<Value>,
}

#[derive(Debug, thiserror::Error)]
pub enum AnalyzeError {
    #[error("cannot read source: {0}")]
    Source(String),
    #[error("ffprobe did not recognize the file: {0}")]
    Probe(String),
    #[error("{0}")]
    Invalid(String),
}

/// Runs ffprobe and MediaInfo. Sources with a transformation or headers are read by the tools via
/// the internal endpoint, others directly. If MediaInfo fails, only ffprobe continues.
pub async fn run(
    state: &AppState,
    source: Arc<ResolvedSource>,
    file_name: Option<&str>,
) -> Result<ProbeResult, AnalyzeError> {
    let settings = state.settings().snapshot();
    let timeout = Duration::from_secs(settings.int(keys::ANALYSIS_TIMEOUT).max(1) as u64);
    let tools = ToolPaths::from_settings(&settings);

    let direct = source
        .direct_input()
        .map_err(|e| AnalyzeError::Source(e.to_string()))?;
    // the registration must live while the tools run
    let (input, _registration) = match direct {
        Some(input) => (input, None),
        None => {
            // verifies decoding before the tools start (a clearer error)
            source
                .plain_size()
                .await
                .map_err(|e| AnalyzeError::Source(e.to_string()))?;
            let registration = state.internal().register(Arc::clone(&source));
            let url = state
                .internal()
                .url(registration.id, state.secrets().current().hmac_key());
            (
                FfmpegInput {
                    input: url,
                    pre_input_args: Vec::new(),
                    is_network: true,
                },
                Some(registration),
            )
        }
    };

    let (ffprobe, mediainfo) =
        tokio::join!(probe::ffprobe(&tools.ffprobe, &input, timeout), async {
            if input.is_network {
                mediainfo_from_sample(&tools.mediainfo, &source, file_name, timeout).await
            } else {
                probe::mediainfo(&tools.mediainfo, &input.input, timeout)
                    .await
                    .map_err(|e| e.to_string())
            }
        },);
    let ffprobe = ffprobe.map_err(|e| AnalyzeError::Probe(e.to_string()))?;
    let mediainfo = match mediainfo {
        Ok(v) => Some(v),
        Err(err) => {
            tracing::info!(error = %err, "mediainfo unavailable, continuing with ffprobe only");
            None
        }
    };
    let analysis = analyze(&ffprobe, mediainfo.as_ref(), file_name)
        .map_err(|e| AnalyzeError::Invalid(e.to_string()))?;
    let summary = summarize(&analysis.streams, analysis.chapters_count);
    Ok(ProbeResult {
        analysis,
        summary,
        ffprobe,
        mediainfo,
    })
}

/// How much data from the start of a network source MediaInfo gets (the container header with tracks).
const MEDIAINFO_SAMPLE_BYTES: u64 = 32 * 1024 * 1024;

/// MediaInfo cannot reliably read URLs (not at all on Windows), so for network and transformed
/// sources it gets the start of the file in a temporary file, which is deleted after analysis. Tracks, languages
/// and HDR are in the container header; duration and size come from ffprobe in the analysis.
async fn mediainfo_from_sample(
    program: &str,
    source: &ResolvedSource,
    file_name: Option<&str>,
    timeout: Duration,
) -> Result<Value, String> {
    let sample = download_head(source, file_name)
        .await
        .map_err(|e| format!("sample for mediainfo: {e}"))?;
    let path = sample.to_string_lossy().into_owned();
    probe::mediainfo(program, &path, timeout)
        .await
        .map_err(|e| e.to_string())
    // `sample` (TempPath) is deleted here
}

async fn download_head(
    source: &ResolvedSource,
    file_name: Option<&str>,
) -> std::io::Result<tempfile::TempPath> {
    let size = source.plain_size().await.map_err(std::io::Error::other)?;
    let Some(end) = size.min(MEDIAINFO_SAMPLE_BYTES).checked_sub(1) else {
        return Err(std::io::Error::other("empty source"));
    };
    let mut stream = source
        .open(Some(Span { start: 0, end }))
        .await
        .map_err(std::io::Error::other)?;
    // the extension from the source helps MediaInfo recognize the format
    let suffix = file_name
        .and_then(|n| std::path::Path::new(n).extension())
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let (file, path) = tempfile::Builder::new()
        .prefix("kinovna-mediainfo-")
        .suffix(&suffix)
        .tempfile()?
        .into_parts();
    let mut out = tokio::fs::File::from_std(file);
    while let Some(chunk) = stream.next().await {
        out.write_all(&chunk?).await?;
    }
    out.flush().await?;
    Ok(path)
}

pub fn summary_row(s: &FileSummary) -> Summary {
    Summary {
        resolution_class: s.resolution_class.clone(),
        video_codec: s.video_codec.clone(),
        hdr_formats: hdr_set(&s.hdr_formats),
        dv_profile: s.dv_profile,
        best_audio: s.best_audio.clone(),
        has_atmos: s.has_atmos,
        has_dtsx: s.has_dtsx,
        has_lossless_audio: s.has_lossless_audio,
        audio_languages: Json(s.audio_languages.clone()),
        subtitle_languages: Json(s.subtitle_languages.clone()),
        chapters_count: s.chapters_count,
    }
}

pub fn stream_rows(media_file_id: Uuid, analysis: &Analysis) -> Vec<StreamRow> {
    analysis
        .streams
        .iter()
        .map(|s| StreamRow {
            id: Uuid::now_v7(),
            media_file_id,
            stream_index: s.stream_index,
            kind: s.kind().as_str().to_owned(),
            codec: s.codec.clone(),
            codec_commercial: s.codec_commercial.clone(),
            profile: s.profile.clone(),
            level: s.level.clone(),
            bitrate: s.bitrate,
            language: s.language.clone(),
            title: s.title.clone(),
            is_default: s.is_default,
            is_forced: s.is_forced,
            width: s.width,
            height: s.height,
            frame_rate: s.frame_rate,
            is_vfr: s.is_vfr,
            bit_depth: s.bit_depth,
            chroma: s.chroma.clone(),
            scan_type: s.scan_type.clone(),
            color_primaries: s.color_primaries.clone(),
            color_transfer: s.color_transfer.clone(),
            color_matrix: s.color_matrix.clone(),
            hdr_formats: hdr_set(&s.hdr_formats),
            dv_profile: s.dv_profile,
            dv_level: s.dv_level,
            dv_bl_compat: s.dv_bl_compat,
            dv_has_el: s.dv_has_el,
            mastering_display: s.mastering_display.clone(),
            max_cll: s.max_cll,
            max_fall: s.max_fall,
            channels: s.channels,
            channel_layout: s.channel_layout.clone(),
            sample_rate: s.sample_rate,
            audio_bit_depth: s.audio_bit_depth,
            is_lossless: s.is_lossless,
            spatial: s.spatial.as_str().to_owned(),
            is_commentary: s.is_commentary,
            is_text: s.is_text,
            is_sdh: s.is_sdh,
            element_count: s.element_count,
        })
        .collect()
}

/// Size of the start and end of the file in the quick hash.
const HASH_CHUNK: u64 = 1024 * 1024;

fn digest(size: u64, head: &[u8], tail: &[u8]) -> [u8; 8] {
    let mut hasher = xxhash_rust::xxh3::Xxh3::new();
    hasher.update(&size.to_le_bytes());
    hasher.update(head);
    hasher.update(tail);
    hasher.digest().to_be_bytes()
}

/// Quick hash of a local file (server specification 5.6): xxh3-64 over
/// `size (LE u64) ‖ first 1 MiB ‖ last 1 MiB` of stored (encoded) bytes.
pub async fn quick_hash(source: &ResolvedSource, size: u64) -> Result<[u8; 8], AnalyzeError> {
    let read = |start: u64, end: u64| async move {
        kinovna_media::transformed::read_range(source.provider.as_ref(), &source.stored, start, end)
            .await
            .map_err(|e| AnalyzeError::Source(e.to_string()))
    };
    if size == 0 {
        return Ok(digest(0, &[], &[]));
    }
    let head = read(0, size.min(HASH_CHUNK) - 1).await?;
    let tail = read(size.saturating_sub(HASH_CHUNK), size - 1).await?;
    Ok(digest(size, &head, &tail))
}

/// The same quick hash directly from a file on disk (finding in a scan, watcher).
pub fn quick_hash_file(path: &std::path::Path) -> std::io::Result<[u8; 8]> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut read = |start: u64, len: u64| -> std::io::Result<Vec<u8>> {
        let mut buf = vec![0; len as usize];
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut buf)?;
        Ok(buf)
    };
    if size == 0 {
        return Ok(digest(0, &[], &[]));
    }
    let head = read(0, size.min(HASH_CHUNK))?;
    let tail_start = size.saturating_sub(HASH_CHUNK);
    let tail = read(tail_start, size - tail_start)?;
    Ok(digest(size, &head, &tail))
}

/// Stored track back as `StreamInfo` (recalculating the summary after a manual edit).
pub fn stream_info(s: &StreamRow) -> kinovna_media::analysis::StreamInfo {
    use kinovna_media::analysis::{HdrFormat, Spatial, StreamInfo, StreamKind};
    StreamInfo {
        stream_index: s.stream_index,
        kind: StreamKind::parse(&s.kind),
        codec: s.codec.clone(),
        codec_commercial: s.codec_commercial.clone(),
        profile: s.profile.clone(),
        level: s.level.clone(),
        bitrate: s.bitrate,
        language: s.language.clone(),
        title: s.title.clone(),
        is_default: s.is_default,
        is_forced: s.is_forced,
        width: s.width,
        height: s.height,
        frame_rate: s.frame_rate,
        is_vfr: s.is_vfr,
        bit_depth: s.bit_depth,
        chroma: s.chroma.clone(),
        scan_type: s.scan_type.clone(),
        color_primaries: s.color_primaries.clone(),
        color_transfer: s.color_transfer.clone(),
        color_matrix: s.color_matrix.clone(),
        hdr_formats: s
            .hdr_formats
            .as_deref()
            .map(|h| h.split(',').filter_map(HdrFormat::parse).collect())
            .unwrap_or_default(),
        dv_profile: s.dv_profile,
        dv_level: s.dv_level,
        dv_bl_compat: s.dv_bl_compat,
        dv_has_el: s.dv_has_el,
        mastering_display: s.mastering_display.clone(),
        max_cll: s.max_cll,
        max_fall: s.max_fall,
        channels: s.channels,
        channel_layout: s.channel_layout.clone(),
        sample_rate: s.sample_rate,
        audio_bit_depth: s.audio_bit_depth,
        is_lossless: s.is_lossless,
        spatial: Spatial::parse(&s.spatial),
        is_commentary: s.is_commentary,
        is_text: s.is_text,
        is_sdh: s.is_sdh,
        element_count: s.element_count,
    }
}

/// Recalculates the file summary from tracks including manual edits and saves it.
pub async fn recompute_summary(
    state: &AppState,
    file_id: Uuid,
    chapters_count: i16,
) -> Result<(), sqlx::Error> {
    let versions = crate::routes::items::Versions::load_files(state, &[file_id]).await?;
    let streams: Vec<_> = versions
        .streams(file_id)
        .into_iter()
        .map(|(s, _)| stream_info(&s))
        .collect();
    let summary = summarize(&streams, chapters_count);
    kinovna_db::files::update_summary(state.db(), file_id, &summary_row(&summary)).await
}
