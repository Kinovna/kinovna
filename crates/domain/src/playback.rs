//! Playback decision engine (server specification 5.10). A pure function without I/O: it receives file
//! versions with tracks, the device profile and the transcode policy, and returns a plan. URLs are filled in by the API.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::profiles::CapabilityProfile;

#[cfg(test)]
mod tests;

// --- input ---

/// One version (file) of an item.
#[derive(Debug, Clone, Default)]
pub struct FileCandidate {
    pub id: Uuid,
    pub container: Option<String>,
    /// The source can be delivered via `/stream` (Range support, status `ok`).
    pub direct_ok: bool,
    pub bitrate: Option<i64>,
    pub video: Option<VideoTrack>,
    pub audio: Vec<AudioTrack>,
    /// Generated compatible tracks (`external_tracks`, `source = generated`).
    pub generated_audio: Vec<GeneratedAudio>,
    pub subtitles: Vec<SubtitleTrack>,
}

#[derive(Debug, Clone, Default)]
pub struct VideoTrack {
    pub codec: String,
    pub width: i32,
    pub height: i32,
    pub bit_depth: Option<i32>,
    /// `hdr10`, `hdr10plus`, `hlg`, `dv`.
    pub hdr: Vec<String>,
    pub dv_profile: Option<i32>,
    pub dv_bl_compat: Option<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct AudioTrack {
    pub index: i32,
    pub codec: String,
    pub channels: Option<i32>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_commentary: bool,
}

#[derive(Debug, Clone)]
pub struct GeneratedAudio {
    pub id: Uuid,
    pub derived_from_stream: i32,
    pub codec: String,
    pub channels: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubtitleRef {
    Embedded(i32),
    External(Uuid),
}

#[derive(Debug, Clone)]
pub struct SubtitleTrack {
    pub track: SubtitleRef,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_forced: bool,
    pub is_sdh: bool,
    pub is_default: bool,
}

/// When to enable subtitles automatically (user setting, when they chose nothing for the title).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleMode {
    /// Never (not even forced subtitles).
    Off,
    /// Only forced subtitles in the audio language (translation of foreign-language passages).
    #[default]
    Forced,
    /// Full subtitles when the audio is not in a language the user understands; otherwise forced.
    Foreign,
    /// Always full subtitles in the preferred language.
    Always,
}

/// User default subtitles: mode, subtitle languages and languages they understand (audio).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SubtitleRule {
    pub mode: SubtitleMode,
    /// Subtitle languages in order (ISO 639-2).
    pub languages: Vec<String>,
    /// Audio languages the user understands (for `Foreign`).
    pub understood: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleChoice {
    /// The server picks (forced subtitles in the audio language).
    Auto,
    Off,
    Track(SubtitleRef),
}

#[derive(Debug, Clone)]
pub struct PlanRequest {
    /// A specific version; otherwise the engine picks the best.
    pub file_id: Option<Uuid>,
    pub audio_stream: Option<i32>,
    pub subtitle: SubtitleChoice,
    /// Preferred audio languages (ISO 639-2) in order.
    pub audio_languages: Vec<String>,
    /// Preferred subtitle languages for `SubtitleChoice::Auto` (series preference).
    pub subtitle_languages: Vec<String>,
    /// User default subtitles when the title (series) has no choice.
    pub subtitle_rule: SubtitleRule,
}

/// Audio transcode targets (`transcode.*` settings).
#[derive(Debug, Clone)]
pub struct TranscodePolicy {
    /// Allowed target codecs in order of preference (`eac3`, `ac3`, `aac`).
    pub codecs: Vec<String>,
    pub surround_kbps: i32,
    pub stereo_kbps: i32,
}

impl Default for TranscodePolicy {
    fn default() -> Self {
        Self {
            codecs: vec!["eac3".into(), "ac3".into(), "aac".into()],
            surround_kbps: 640,
            stereo_kbps: 256,
        }
    }
}

// --- output ---

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Direct,
    Remux,
    AudioTranscode,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct VideoOut {
    pub codec: String,
    /// HDR format the video is played in (`None` = SDR).
    pub hdr: Option<String>,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AudioMode {
    /// Track unchanged (direct or HLS copy).
    Copy,
    /// Generated compatible track (sidecar).
    Generated,
    Transcode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AudioOut {
    pub source_stream: i32,
    pub mode: AudioMode,
    /// ID of the generated track (`mode = generated`).
    pub generated_id: Option<Uuid>,
    pub output_codec: String,
    pub channels: Option<i32>,
    pub bitrate_kbps: Option<i32>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Playable {
    /// The device plays the track unchanged.
    Direct,
    Generated,
    Transcode,
    /// The device cannot play the track and HLS is not available.
    No,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AudioOption {
    pub stream: i32,
    pub codec: String,
    pub channels: Option<i32>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_commentary: bool,
    pub playable: Playable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleDelivery {
    /// The client reads the track directly from the file (direct only).
    Embedded,
    /// The server offers the file (`/subtitles/...`).
    External,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleOut {
    pub track: SubtitleRef,
    pub codec: String,
    /// Format in which the client receives it (`webvtt`, `ass`, `srt`, `pgs`, ...).
    pub format: String,
    pub delivery: SubtitleDelivery,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_forced: bool,
    pub is_sdh: bool,
    pub available: bool,
    pub reason: Option<String>,
    pub selected: bool,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub method: Method,
    pub file_id: Uuid,
    pub video: Option<VideoOut>,
    pub audio: Option<AudioOut>,
    pub audio_options: Vec<AudioOption>,
    pub subtitles: Vec<SubtitleOut>,
    pub reasons: Vec<String>,
}

// --- engine ---

/// Picks a version and builds the plan. `None` only for an empty list or a nonexistent `file_id`.
pub fn plan(
    files: &[FileCandidate],
    profile: &CapabilityProfile,
    req: &PlanRequest,
    policy: &TranscodePolicy,
) -> Option<Plan> {
    if let Some(id) = req.file_id {
        let file = files.iter().find(|f| f.id == id)?;
        return Some(plan_file(file, profile, req, policy));
    }
    files
        .iter()
        .map(|f| plan_file(f, profile, req, policy))
        .min_by_key(rank)
}

/// Version ordering: method, then resolution and HDR (descending). Stable for equal versions (first wins).
fn rank(p: &Plan) -> (Method, std::cmp::Reverse<i64>, std::cmp::Reverse<u8>) {
    let (area, hdr) = p.video.as_ref().map_or((0, 0), |v| {
        (
            i64::from(v.width) * i64::from(v.height),
            hdr_rank(v.hdr.as_deref()),
        )
    });
    (p.method, std::cmp::Reverse(area), std::cmp::Reverse(hdr))
}

fn hdr_rank(hdr: Option<&str>) -> u8 {
    match hdr {
        Some("dv") => 4,
        Some("hdr10plus") => 3,
        Some("hdr10") => 2,
        Some("hlg") => 1,
        _ => 0,
    }
}

pub fn plan_file(
    file: &FileCandidate,
    profile: &CapabilityProfile,
    req: &PlanRequest,
    policy: &TranscodePolicy,
) -> Plan {
    let mut reasons = Vec::new();

    // 2. video
    let video = match &file.video {
        Some(v) => match check_video(v, profile) {
            Ok(out) => Some(out),
            Err(reason) => {
                reasons.push(reason);
                None
            }
        },
        None => None,
    };
    let video_ok = file.video.is_none() || video.is_some();

    if let (Some(max), Some(bitrate)) = (profile.max_bitrate, file.bitrate)
        && bitrate > max
    {
        reasons.push(format!("bitrate_exceeds_limit:{bitrate}"));
    }

    // 3. audio
    let audio_options: Vec<AudioOption> = file
        .audio
        .iter()
        .map(|a| AudioOption {
            stream: a.index,
            codec: a.codec.clone(),
            channels: a.channels,
            language: a.language.clone(),
            title: a.title.clone(),
            is_commentary: a.is_commentary,
            playable: playable(a, file, profile, policy),
        })
        .collect();

    let audio = pick_audio(file, req).map(|track| resolve_audio(track, file, profile, policy));
    if let Some(Err(reason)) = &audio {
        reasons.push(reason.clone());
    }
    let audio = audio.and_then(Result::ok);
    let audio_ok = file.audio.is_empty() || audio.is_some();
    if let Some(a) = &audio
        && a.mode != AudioMode::Copy
        && let Some(src) = file.audio.iter().find(|t| t.index == a.source_stream)
    {
        reasons.push(format!("audio_codec_unsupported:{}", src.codec));
    }

    // 4. container and delivery
    let container = file.container.as_deref().unwrap_or("unknown");
    let container_ok = profile.containers.iter().any(|c| c == container);
    let copy_audio = audio.as_ref().is_none_or(|a| a.mode == AudioMode::Copy);
    let method = if !video_ok || !audio_ok {
        Method::Unsupported
    } else if copy_audio && container_ok && profile.delivery.direct && file.direct_ok {
        Method::Direct
    } else if profile.delivery.hls {
        if !container_ok {
            reasons.push(format!("container:{container}"));
        }
        if !file.direct_ok && container_ok && copy_audio {
            reasons.push("source_not_seekable".into());
        }
        match audio.as_ref().map(|a| a.mode) {
            Some(AudioMode::Transcode) => Method::AudioTranscode,
            _ => Method::Remux,
        }
    } else {
        if !container_ok {
            reasons.push(format!("container:{container}"));
        } else if !file.direct_ok {
            reasons.push("source_not_seekable".into());
        } else {
            reasons.push("hls_unavailable".into());
        }
        Method::Unsupported
    };

    let subtitles = plan_subtitles(
        file,
        profile,
        method,
        audio.as_ref(),
        req.subtitle,
        &req.subtitle_languages,
        &req.subtitle_rule,
    );

    Plan {
        method,
        file_id: file.id,
        video,
        audio,
        audio_options,
        subtitles,
        reasons,
    }
}

fn check_video(v: &VideoTrack, profile: &CapabilityProfile) -> Result<VideoOut, String> {
    let caps: Vec<_> = profile
        .video
        .iter()
        .filter(|c| c.codec == v.codec)
        .collect();
    if caps.is_empty() {
        return Err(format!("video_codec:{}", v.codec));
    }
    let fits: Vec<_> = caps
        .iter()
        .filter(|c| v.width <= c.max_width && v.height <= c.max_height)
        .collect();
    if fits.is_empty() {
        return Err(format!("resolution:{}x{}", v.width, v.height));
    }
    let depth = v.bit_depth.unwrap_or(8);
    let fits: Vec<_> = fits
        .into_iter()
        .filter(|c| depth <= c.max_bit_depth)
        .collect();
    if fits.is_empty() {
        return Err(format!("bit_depth:{depth}"));
    }
    let hdr = fits
        .iter()
        .find_map(|c| output_hdr(v, &c.hdr, &c.dv_profiles))
        .ok_or_else(|| format!("hdr_format:{}", primary_hdr(v)))?;
    Ok(VideoOut {
        codec: v.codec.clone(),
        hdr,
        width: v.width,
        height: v.height,
    })
}

fn primary_hdr(v: &VideoTrack) -> &str {
    ["dv", "hdr10plus", "hdr10", "hlg"]
        .into_iter()
        .find(|h| v.hdr.iter().any(|x| x == h))
        .unwrap_or("sdr")
}

/// HDR output for the given capabilities: `Some(None)` = SDR, `None` = cannot play.
fn output_hdr(v: &VideoTrack, hdr: &[String], dv_profiles: &[i32]) -> Option<Option<String>> {
    let has = |f: &str| v.hdr.iter().any(|h| h == f);
    let can = |f: &str| hdr.iter().any(|h| h == f);
    if has("dv") {
        if v.dv_profile.is_some_and(|p| dv_profiles.contains(&p)) {
            return Some(Some("dv".into()));
        }
        // fall back to the base layer (profiles 7 and 8; 8.2 is SDR)
        let base = match v.dv_bl_compat {
            Some(1 | 6) => Some("hdr10"),
            Some(4) => Some("hlg"),
            Some(2) => return Some(None),
            Some(_) => None,
            None => ["hdr10plus", "hdr10", "hlg"].into_iter().find(|f| has(f)),
        };
        return match base {
            Some("hdr10plus") if can("hdr10plus") => Some(Some("hdr10plus".into())),
            Some("hdr10plus" | "hdr10") if can("hdr10") => Some(Some("hdr10".into())),
            Some("hlg") if can("hlg") => Some(Some("hlg".into())),
            _ => None,
        };
    }
    if has("hdr10plus") {
        if can("hdr10plus") {
            return Some(Some("hdr10plus".into()));
        }
        return can("hdr10").then(|| Some("hdr10".into()));
    }
    if has("hdr10") {
        return can("hdr10").then(|| Some("hdr10".into()));
    }
    if has("hlg") {
        return can("hlg").then(|| Some("hlg".into()));
    }
    Some(None)
}

fn codec_matches(cap: &str, codec: &str) -> bool {
    cap == codec || (cap == "pcm" && codec.starts_with("pcm_"))
}

fn audio_supported(track: &AudioTrack, profile: &CapabilityProfile) -> bool {
    if profile
        .audio_passthrough
        .iter()
        .any(|c| codec_matches(c, &track.codec))
    {
        return true;
    }
    let channels = track.channels.unwrap_or(2);
    profile
        .audio
        .iter()
        .any(|c| codec_matches(&c.codec, &track.codec) && channels <= c.max_channels)
}

fn generated_for<'a>(
    track: &AudioTrack,
    file: &'a FileCandidate,
    profile: &CapabilityProfile,
) -> Option<&'a GeneratedAudio> {
    file.generated_audio.iter().find(|g| {
        g.derived_from_stream == track.index
            && profile
                .audio
                .iter()
                .any(|c| c.codec == g.codec && g.channels <= c.max_channels)
    })
}

fn playable(
    track: &AudioTrack,
    file: &FileCandidate,
    profile: &CapabilityProfile,
    policy: &TranscodePolicy,
) -> Playable {
    if audio_supported(track, profile) {
        Playable::Direct
    } else if !profile.delivery.hls {
        Playable::No
    } else if generated_for(track, file, profile).is_some() {
        Playable::Generated
    } else if transcode_target(track, profile, policy).is_some() {
        Playable::Transcode
    } else {
        Playable::No
    }
}

/// Track by request, then language preferences, then `is_default`, then first.
fn pick_audio<'a>(file: &'a FileCandidate, req: &PlanRequest) -> Option<&'a AudioTrack> {
    if let Some(index) = req.audio_stream
        && let Some(t) = file.audio.iter().find(|t| t.index == index)
    {
        return Some(t);
    }
    let main = || file.audio.iter().filter(|t| !t.is_commentary);
    for lang in &req.audio_languages {
        let same = || main().filter(|t| t.language.as_deref() == Some(lang.as_str()));
        if let Some(t) = same().find(|t| t.is_default).or_else(|| same().next()) {
            return Some(t);
        }
    }
    main()
        .find(|t| t.is_default)
        .or_else(|| main().next())
        .or_else(|| file.audio.first())
}

fn resolve_audio(
    track: &AudioTrack,
    file: &FileCandidate,
    profile: &CapabilityProfile,
    policy: &TranscodePolicy,
) -> Result<AudioOut, String> {
    let copy = |t: &AudioTrack| AudioOut {
        source_stream: t.index,
        mode: AudioMode::Copy,
        generated_id: None,
        output_codec: t.codec.clone(),
        channels: t.channels,
        bitrate_kbps: None,
        language: t.language.clone(),
    };
    if audio_supported(track, profile) {
        return Ok(copy(track));
    }
    // sidecar and transcode go only via HLS
    if profile.delivery.hls
        && let Some(g) = generated_for(track, file, profile)
    {
        return Ok(AudioOut {
            source_stream: track.index,
            mode: AudioMode::Generated,
            generated_id: Some(g.id),
            output_codec: g.codec.clone(),
            channels: Some(g.channels),
            bitrate_kbps: None,
            language: track.language.clone(),
        });
    }
    // another supported track of the same language (and the same kind), with the most channels
    if let Some(alt) = file
        .audio
        .iter()
        .filter(|t| {
            t.index != track.index
                && t.language.is_some()
                && t.language == track.language
                && t.is_commentary == track.is_commentary
                && audio_supported(t, profile)
        })
        .max_by_key(|t| (t.channels.unwrap_or(2), std::cmp::Reverse(t.index)))
    {
        return Ok(copy(alt));
    }
    if !profile.delivery.hls {
        return Err(format!("audio_codec:{}", track.codec));
    }
    transcode_target(track, profile, policy).ok_or_else(|| format!("audio_codec:{}", track.codec))
}

/// Transcode target: a multichannel source → `eac3`/`ac3` (max. 5.1), otherwise (or without them) `aac` stereo.
fn transcode_target(
    track: &AudioTrack,
    profile: &CapabilityProfile,
    policy: &TranscodePolicy,
) -> Option<AudioOut> {
    let channels = track.channels.unwrap_or(2);
    let device_has = |codec: &str, ch: i32| {
        profile
            .audio
            .iter()
            .any(|c| c.codec == codec && ch <= c.max_channels)
    };
    let out = |codec: &str, ch: i32, kbps: i32| AudioOut {
        source_stream: track.index,
        mode: AudioMode::Transcode,
        generated_id: None,
        output_codec: codec.to_owned(),
        channels: Some(ch),
        bitrate_kbps: Some(kbps),
        language: track.language.clone(),
    };
    if channels > 2 {
        let surround = channels.min(6);
        if let Some(codec) = policy
            .codecs
            .iter()
            .find(|c| matches!(c.as_str(), "eac3" | "ac3") && device_has(c, surround))
        {
            return Some(out(codec, surround, policy.surround_kbps));
        }
    }
    let stereo = channels.min(2);
    (policy.codecs.iter().any(|c| c == "aac") && device_has("aac", stereo))
        .then(|| out("aac", stereo, policy.stereo_kbps))
}

/// Normalized subtitle format (`subrip` → `srt`, `hdmv_pgs_subtitle` → `pgs`, ...).
pub fn subtitle_format(codec: &str) -> &str {
    match codec {
        "subrip" | "srt" | "text" => "srt",
        "ass" | "ssa" => "ass",
        "webvtt" | "vtt" => "webvtt",
        "mov_text" => "mov_text",
        "hdmv_pgs_subtitle" | "pgssub" | "pgs" | "sup" => "pgs",
        "dvb_subtitle" | "dvb" => "dvb",
        "dvd_subtitle" | "vobsub" | "sub" => "vobsub",
        other => other,
    }
}

fn is_image_subtitle(format: &str) -> bool {
    matches!(format, "pgs" | "dvb" | "vobsub")
}

fn plan_subtitles(
    file: &FileCandidate,
    profile: &CapabilityProfile,
    method: Method,
    audio: Option<&AudioOut>,
    choice: SubtitleChoice,
    preferred: &[String],
    rule: &SubtitleRule,
) -> Vec<SubtitleOut> {
    let caps = &profile.subtitles;
    let direct = method == Method::Direct;
    let mut out: Vec<SubtitleOut> = file
        .subtitles
        .iter()
        .map(|t| {
            let source = subtitle_format(&t.codec);
            let embedded = matches!(t.track, SubtitleRef::Embedded(_));
            let renders = |f: &str| caps.render_text.iter().any(|x| x == f);
            let (format, delivery, reason) = if is_image_subtitle(source) {
                let reason = if !embedded {
                    Some("external_image_subtitle".to_owned())
                } else if !caps.render_image.iter().any(|x| x == source) {
                    Some(format!("image_subtitle_unsupported:{source}"))
                } else if !direct {
                    Some("image_subtitle_requires_direct".to_owned())
                } else {
                    None
                };
                (source.to_owned(), SubtitleDelivery::Embedded, reason)
            } else if embedded && caps.embedded && direct {
                (source.to_owned(), SubtitleDelivery::Embedded, None)
            } else if source == "ass" && renders("ass") {
                ("ass".to_owned(), SubtitleDelivery::External, None)
            } else if renders("webvtt") {
                ("webvtt".to_owned(), SubtitleDelivery::External, None)
            } else {
                (
                    source.to_owned(),
                    SubtitleDelivery::External,
                    Some(format!("subtitle_format:{source}")),
                )
            };
            SubtitleOut {
                track: t.track,
                codec: t.codec.clone(),
                format,
                delivery,
                language: t.language.clone(),
                title: t.title.clone(),
                is_forced: t.is_forced,
                is_sdh: t.is_sdh,
                available: reason.is_none(),
                reason,
                selected: false,
            }
        })
        .collect();

    let selected = match choice {
        SubtitleChoice::Off => None,
        SubtitleChoice::Track(r) => out.iter().position(|s| s.track == r && s.available),
        // the title (series) choice takes precedence, otherwise the user setting; full subtitles
        // in the preferred language, otherwise forced subtitles in the audio language (foreign-language passages)
        SubtitleChoice::Auto => {
            let audio_lang = audio.and_then(|a| a.language.as_deref());
            let full_langs: &[String] = if !preferred.is_empty() {
                preferred
            } else {
                match rule.mode {
                    SubtitleMode::Always => &rule.languages,
                    // understands the audio (or the audio language is unknown): full subtitles not needed
                    SubtitleMode::Foreign
                        if audio_lang.is_some_and(|l| !rule.understood.iter().any(|u| u == l)) =>
                    {
                        &rule.languages
                    }
                    _ => &[],
                }
            };
            let full = full_langs.iter().find_map(|lang| {
                out.iter().position(|s| {
                    s.available && !s.is_forced && s.language.as_deref() == Some(lang.as_str())
                })
            });
            let forced = || {
                audio_lang.and_then(|lang| {
                    out.iter().position(|s| {
                        s.available && s.is_forced && s.language.as_deref() == Some(lang)
                    })
                })
            };
            if preferred.is_empty() && rule.mode == SubtitleMode::Off {
                None
            } else {
                full.or_else(forced)
            }
        }
    };
    if let Some(i) = selected {
        out[i].selected = true;
    }
    out
}
