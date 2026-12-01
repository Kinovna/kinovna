//! Playback: device profile, decision engine inputs and signed stream URLs.

use kinovna_db::devices::{self, DeviceRow};
use kinovna_db::files::FileRow;
use kinovna_db::media::StreamRow;
use std::sync::Arc;

use kinovna_domain::playback::{
    AudioMode, AudioTrack, FileCandidate, GeneratedAudio, Plan, SubtitleRef, SubtitleTrack,
    TranscodePolicy, VideoTrack,
};
use kinovna_domain::profiles::{self, CapabilityProfile};
use kinovna_domain::settings::{Snapshot, keys};
use kinovna_domain::signing;
use kinovna_extensions::source::FfmpegInput;
use kinovna_media::hls::{HlsAudio, HlsJob, StreamInfo};
use kinovna_media::sidecar;
use serde::Serialize;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::routes::items::Versions;
use crate::services::hls::{NewSession, Session};
use crate::services::internal::Registration;
use crate::services::sources::ext_error;
use crate::state::AppState;

/// Where the device profile comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProfileOrigin {
    /// Stored with the device (client or admin).
    Device,
    /// Overridden platform default profile in settings.
    Settings,
    /// Built-in platform default profile.
    Builtin,
}

/// Valid device profile. An invalid stored profile (e.g. after a schema change) is skipped.
pub async fn device_profile(
    state: &AppState,
    device: &DeviceRow,
) -> AppResult<(CapabilityProfile, ProfileOrigin)> {
    if let Some(stored) = devices::capabilities(state.db(), device.id).await?
        && let Ok(profile) = CapabilityProfile::from_value(&stored)
    {
        return Ok((profile, ProfileOrigin::Device));
    }
    let overrides = state.settings().snapshot().value(keys::DEFAULT_PROFILES);
    if let Some(v) = overrides.get(&device.platform)
        && let Ok(profile) = CapabilityProfile::from_value(v)
    {
        return Ok((profile, ProfileOrigin::Settings));
    }
    profiles::builtin(&device.platform)
        .map(|p| (p, ProfileOrigin::Builtin))
        .ok_or_else(|| {
            AppError::Unavailable(format!("no profile for platform {}", device.platform))
        })
}

pub fn transcode_policy(s: &Snapshot) -> TranscodePolicy {
    TranscodePolicy {
        codecs: s
            .value(keys::TRANSCODE_CODECS)
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|c| c.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        surround_kbps: s.int(keys::TRANSCODE_SURROUND_BITRATE) as i32,
        stereo_kbps: s.int(keys::TRANSCODE_STEREO_BITRATE) as i32,
    }
}

fn hdr_list(set: Option<&str>) -> Vec<String> {
    set.map(|s| {
        s.split(',')
            .filter(|x| !x.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

fn video_track(s: &StreamRow) -> VideoTrack {
    VideoTrack {
        codec: s.codec.clone(),
        width: s.width.unwrap_or_default(),
        height: s.height.unwrap_or_default(),
        bit_depth: s.bit_depth.map(i32::from),
        hdr: hdr_list(s.hdr_formats.as_deref()),
        dv_profile: s.dv_profile.map(i32::from),
        dv_bl_compat: s.dv_bl_compat.map(i32::from),
    }
}

/// Engine input for one version (tracks already with manual edits).
pub fn candidate(versions: &Versions, file: &FileRow) -> FileCandidate {
    let streams: Vec<StreamRow> = versions
        .streams(file.id)
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    let external = versions.external(file.id);
    let mut subtitles: Vec<SubtitleTrack> = streams
        .iter()
        .filter(|s| s.kind == "subtitle")
        .map(|s| SubtitleTrack {
            track: SubtitleRef::Embedded(s.stream_index),
            codec: s.codec.clone(),
            language: s.language.clone(),
            title: s.title.clone(),
            is_forced: s.is_forced,
            is_sdh: s.is_sdh,
            is_default: s.is_default,
        })
        .collect();
    subtitles.extend(
        external
            .iter()
            .filter(|t| t.kind == "subtitle")
            .map(|t| SubtitleTrack {
                track: SubtitleRef::External(t.id),
                codec: t.codec.clone(),
                language: t.language.clone(),
                title: t.title.clone(),
                is_forced: t.is_forced,
                is_sdh: false,
                is_default: false,
            }),
    );
    FileCandidate {
        id: file.id,
        container: file.container.clone(),
        direct_ok: file.supports_range && file.status == "ok",
        bitrate: file.bitrate,
        video: streams.iter().find(|s| s.kind == "video").map(video_track),
        audio: streams
            .iter()
            .filter(|s| s.kind == "audio")
            .map(|s| AudioTrack {
                index: s.stream_index,
                codec: s.codec.clone(),
                channels: s.channels.map(i32::from),
                language: s.language.clone(),
                title: s.title.clone(),
                is_default: s.is_default,
                is_commentary: s.is_commentary,
            })
            .collect(),
        generated_audio: external
            .iter()
            .filter(|t| t.kind == "audio" && t.source == "generated")
            .filter_map(|t| {
                let from = t.derived_from_stream?;
                let source = streams
                    .iter()
                    .find(|s| s.kind == "audio" && s.stream_index == from);
                Some(GeneratedAudio {
                    id: t.id,
                    derived_from_stream: from,
                    codec: t.codec.clone(),
                    // gen_audio generates at most 5.1 (server specification 5.14)
                    channels: sidecar::channels(source.and_then(|s| s.channels).map(i32::from)),
                })
            })
            .collect(),
        subtitles,
    }
}

// --- signed URLs ---

pub fn stream_path(file_id: Uuid) -> String {
    format!("{}/stream/{file_id}", crate::API_PREFIX)
}

pub fn download_path(file_id: Uuid) -> String {
    format!("{}/download", stream_path(file_id))
}

/// Relative signed URL with validity per `playback.signed_url_ttl_hours`.
pub fn signed(state: &AppState, path: &str, user_id: Uuid) -> String {
    format!("{path}?{}", signature_query(state, path, user_id))
}

/// Query `uid`, `exp`, `sig` signing `path` (for HLS the session prefix for all files).
pub fn signature_query(state: &AppState, path: &str, user_id: Uuid) -> String {
    let ttl_hours = state.settings().snapshot().int(keys::SIGNED_URL_TTL).max(1);
    let exp = OffsetDateTime::now_utc().unix_timestamp() + ttl_hours * 3600;
    signing::sign(state.secrets().current().hmac_key(), path, user_id, exp).query()
}

pub fn hls_path(session_id: Uuid) -> String {
    format!("{}/hls/{session_id}", crate::API_PREFIX)
}

/// Validity of the internal URL for ffmpeg (an HLS session and sidecar generation can run long).
const INTERNAL_TTL_SECONDS: i64 = 24 * 3600;
/// Estimated bitrate when the analysis did not determine it.
const DEFAULT_BANDWIDTH: i64 = 20_000_000;

/// Input for ffmpeg: directly (local file, HTTP without transformation), otherwise via an internal
/// loopback URL that is valid while the returned registration lives.
/// `user` = who is playing (a file from a service is opened by their account), `None` = background job.
pub async fn ffmpeg_input(
    state: &AppState,
    file: &FileRow,
    user: Option<Uuid>,
) -> AppResult<(FfmpegInput, Option<Registration>)> {
    let source = crate::services::sources::resolve_file_as(state, file, user).await?;
    Ok(
        match source.direct_input().map_err(|e| ext_error("source", e))? {
            Some(input) => (input, None),
            None => {
                let registration = state.internal().register(Arc::clone(&source));
                let url = state.internal().url_with_ttl(
                    registration.id,
                    state.secrets().current().hmac_key(),
                    INTERNAL_TTL_SECONDS,
                );
                let input = FfmpegInput {
                    input: url,
                    pre_input_args: Vec::new(),
                    is_network: true,
                };
                (input, Some(registration))
            }
        },
    )
}

/// Creates an HLS session for the `remux` or `audio_transcode` plan (ffmpeg starts only with the playlist).
pub async fn start_hls(
    state: &AppState,
    versions: &Versions,
    file: &FileRow,
    plan: &Plan,
    user_id: Uuid,
    device_id: Uuid,
    start_ms: i64,
) -> AppResult<Arc<Session>> {
    let (input, registration) = ffmpeg_input(state, file, Some(user_id)).await?;
    let audio = match &plan.audio {
        None => HlsAudio::None,
        Some(a) => match a.mode {
            AudioMode::Copy => HlsAudio::Copy {
                stream: a.source_stream,
            },
            AudioMode::Generated => {
                let track = versions
                    .external(file.id)
                    .iter()
                    .find(|t| Some(t.id) == a.generated_id)
                    .ok_or(AppError::NotFound)?;
                HlsAudio::Sidecar {
                    path: state
                        .config()
                        .data_dir
                        .join(&track.path)
                        .to_string_lossy()
                        .into_owned(),
                }
            }
            AudioMode::Transcode => HlsAudio::Encode {
                stream: a.source_stream,
                codec: a.output_codec.clone(),
                bitrate_kbps: a.bitrate_kbps.unwrap_or(640),
                channels: a.channels.unwrap_or(2),
            },
        },
    };
    let streams: Vec<StreamRow> = versions
        .streams(file.id)
        .into_iter()
        .map(|(s, _)| s)
        .collect();
    let video = streams.iter().find(|s| s.kind == "video");
    let hdr = plan.video.as_ref().and_then(|v| v.hdr.clone());
    let info = StreamInfo {
        video_codec: video.map(|v| v.codec.clone()),
        profile: video.and_then(|v| v.profile.clone()),
        level: video.and_then(|v| v.level.clone()),
        bit_depth: video.and_then(|v| v.bit_depth).map(i32::from),
        width: video.and_then(|v| v.width),
        height: video.and_then(|v| v.height),
        dv_profile: video.and_then(|v| v.dv_profile).map(i32::from),
        dv_level: video.and_then(|v| v.dv_level).map(i32::from),
        dv_bl_compat: video.and_then(|v| v.dv_bl_compat).map(i32::from),
        audio_codec: plan.audio.as_ref().map(|a| a.output_codec.clone()),
        bandwidth: file.bitrate.filter(|b| *b > 0).unwrap_or(DEFAULT_BANDWIDTH),
        hdr: hdr.clone(),
    };
    let settings = state.settings().snapshot();
    let job = HlsJob {
        input,
        audio,
        video_codec: info.video_codec.clone(),
        dolby_vision: hdr.as_deref() == Some("dv"),
        start_ms: start_ms.max(0),
        segment_seconds: settings.int(keys::HLS_SEGMENT_SECONDS),
    };
    let max = settings.int(keys::HLS_MAX_SESSIONS).max(1) as usize;
    state
        .hls()
        .create(
            NewSession {
                user_id,
                device_id,
                file_id: file.id,
                job,
                info,
                registration,
            },
            max,
        )
        .await
}

/// Content-Type by container.
pub fn content_type(container: Option<&str>) -> &'static str {
    match container {
        Some("mkv") => "video/x-matroska",
        Some("webm") => "video/webm",
        Some("mp4" | "m4v") => "video/mp4",
        Some("mov") => "video/quicktime",
        Some("ts" | "m2ts") => "video/mp2t",
        Some("avi") => "video/x-msvideo",
        Some("mpg") => "video/mpeg",
        Some("wmv") => "video/x-ms-wmv",
        _ => "application/octet-stream",
    }
}
