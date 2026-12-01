//! Normalization of ffprobe and MediaInfo output (server specification 5.6).
//!
//! ffprobe is the source of truth for track indexes, codecs and dimensions. MediaInfo provides commercial names,
//! Atmos/DTS:X, Dolby Vision details, HDR10+, SDH and track bitrates (ffprobe as a fallback).

pub mod lang;
pub mod summary;

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    Video,
    Audio,
    Subtitle,
    Attachment,
}

impl StreamKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Subtitle => "subtitle",
            Self::Attachment => "attachment",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "video" => Some(Self::Video),
            "audio" => Some(Self::Audio),
            "subtitle" => Some(Self::Subtitle),
            "attachment" => Some(Self::Attachment),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HdrFormat {
    Hdr10,
    Hdr10plus,
    Hlg,
    Dv,
}

impl HdrFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hdr10 => "hdr10",
            Self::Hdr10plus => "hdr10plus",
            Self::Hlg => "hlg",
            Self::Dv => "dv",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "hdr10" => Some(Self::Hdr10),
            "hdr10plus" => Some(Self::Hdr10plus),
            "hlg" => Some(Self::Hlg),
            "dv" => Some(Self::Dv),
            _ => None,
        }
    }
}

/// Value for a `SET` column in MariaDB.
pub fn hdr_set(formats: &[HdrFormat]) -> Option<String> {
    (!formats.is_empty()).then(|| {
        formats
            .iter()
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join(",")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Spatial {
    #[default]
    None,
    Atmos,
    Dtsx,
    Auro3d,
}

impl Spatial {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Atmos => "atmos",
            Self::Dtsx => "dtsx",
            Self::Auro3d => "auro3d",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "atmos" => Self::Atmos,
            "dtsx" => Self::Dtsx,
            "auro3d" => Self::Auro3d,
            _ => Self::None,
        }
    }
}

/// Normalized track (matches the `media_streams` table).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StreamInfo {
    pub stream_index: i32,
    pub kind: Option<StreamKind>,
    pub codec: String,
    pub codec_commercial: Option<String>,
    pub profile: Option<String>,
    pub level: Option<String>,
    pub bitrate: Option<i64>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    // video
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
    pub hdr_formats: Vec<HdrFormat>,
    pub dv_profile: Option<i16>,
    pub dv_level: Option<i16>,
    pub dv_bl_compat: Option<i16>,
    pub dv_has_el: Option<bool>,
    pub mastering_display: Option<String>,
    pub max_cll: Option<i32>,
    pub max_fall: Option<i32>,
    // audio
    pub channels: Option<i16>,
    pub channel_layout: Option<String>,
    pub sample_rate: Option<i32>,
    pub audio_bit_depth: Option<i16>,
    pub is_lossless: Option<bool>,
    pub spatial: Spatial,
    pub is_commentary: bool,
    // subtitles
    pub is_text: Option<bool>,
    pub is_sdh: bool,
    pub element_count: Option<i32>,
}

impl StreamInfo {
    pub fn kind(&self) -> StreamKind {
        self.kind.unwrap_or(StreamKind::Attachment)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Analysis {
    /// `mkv`, `mp4`, `ts`, `avi`...
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub bitrate: Option<i64>,
    pub chapters_count: i16,
    pub streams: Vec<StreamInfo>,
    /// Indexes of subtitle tracks suggested as forced (the user confirms in the preview).
    pub suggested_forced: Vec<i32>,
    /// Machine warning codes (`mediainfo_unavailable`, `mediainfo_mismatch`...).
    pub warnings: Vec<String>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AnalysisError {
    #[error("ffprobe output contains no streams")]
    NoStreams,
}

// ---------- JSON helper functions ----------

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Number from a JSON number or a string starting with a number ("1000 cd/m2", "640000").
fn num(v: &Value, key: &str) -> Option<f64> {
    match v.get(key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => {
            let t = text.trim();
            let end = t
                .find(|c: char| !(c.is_ascii_digit() || c == '.'))
                .unwrap_or(t.len());
            t[..end].parse().ok()
        }
        _ => None,
    }
}

fn int(v: &Value, key: &str) -> Option<i64> {
    num(v, key).map(|n| n as i64).filter(|n| *n > 0)
}

fn flag(v: &Value, key: &str) -> bool {
    v.get("disposition")
        .and_then(|d| d.get(key))
        .and_then(Value::as_i64)
        == Some(1)
}

fn tag<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    let tags = v.get("tags")?.as_object()?;
    tags.iter()
        .find(|(k, _)| {
            k.eq_ignore_ascii_case(key)
                || k.to_ascii_lowercase()
                    .starts_with(&format!("{}-", key.to_ascii_lowercase()))
        })
        .and_then(|(_, v)| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn contains_ci(haystack: Option<&str>, needle: &str) -> bool {
    haystack.is_some_and(|h| {
        h.to_ascii_lowercase()
            .contains(&needle.to_ascii_lowercase())
    })
}

/// Tokens of MediaInfo values separated by " / " (e.g. `X / MA / Core`).
fn tokens(v: Option<&str>) -> Vec<&str> {
    v.map(|s| {
        s.split('/')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .collect()
    })
    .unwrap_or_default()
}

/// Frame rate from "24000/1001".
fn rate(v: &Value, key: &str) -> Option<f64> {
    let (a, b) = s(v, key)?.split_once('/')?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (b > 0.0 && a > 0.0).then(|| (a / b * 1000.0).round() / 1000.0)
}

// ---------- ffprobe ↔ MediaInfo pairing ----------

fn mi_kind(track: &Value) -> Option<StreamKind> {
    match s(track, "@type")? {
        "Video" => Some(StreamKind::Video),
        "Audio" => Some(StreamKind::Audio),
        "Text" => Some(StreamKind::Subtitle),
        _ => None,
    }
}

fn ff_kind(stream: &Value) -> Option<StreamKind> {
    match s(stream, "codec_type")? {
        "video" if flag(stream, "attached_pic") => Some(StreamKind::Attachment),
        "video" => Some(StreamKind::Video),
        "audio" => Some(StreamKind::Audio),
        "subtitle" => Some(StreamKind::Subtitle),
        "attachment" => Some(StreamKind::Attachment),
        _ => None,
    }
}

/// Returns for each ffprobe track the matching MediaInfo track (if there is one).
fn pair<'a>(
    streams: &[(usize, &Value, StreamKind)],
    mediainfo: Option<&'a Value>,
    warnings: &mut Vec<String>,
) -> Vec<Option<&'a Value>> {
    let tracks: Vec<(&Value, StreamKind)> = mediainfo
        .and_then(|m| m.get("media")?.get("track")?.as_array())
        .map(|t| {
            t.iter()
                .filter_map(|t| mi_kind(t).map(|k| (t, k)))
                .collect()
        })
        .unwrap_or_default();
    if tracks.is_empty() {
        return vec![None; streams.len()];
    }
    // 1) StreamOrder == ffprobe index and the same type
    let by_order: Vec<Option<&Value>> = streams
        .iter()
        .map(|(index, _, kind)| {
            tracks
                .iter()
                .find(|(t, k)| {
                    k == kind
                        && s(t, "StreamOrder").and_then(|o| o.parse::<usize>().ok()) == Some(*index)
                })
                .map(|(t, _)| *t)
        })
        .collect();
    let pairable = streams
        .iter()
        .filter(|(_, _, k)| *k != StreamKind::Attachment)
        .count();
    if by_order.iter().filter(|t| t.is_some()).count() == pairable {
        return by_order;
    }
    // 2) n-th track of the given type ↔ n-th track of the given type
    let count = |k: StreamKind, list: &mut dyn Iterator<Item = StreamKind>| {
        list.filter(|x| *x == k).count()
    };
    for k in [StreamKind::Video, StreamKind::Audio, StreamKind::Subtitle] {
        if count(k, &mut streams.iter().map(|x| x.2)) != count(k, &mut tracks.iter().map(|x| x.1)) {
            warnings.push("mediainfo_mismatch".into());
            break;
        }
    }
    let mut used = [0usize; 3];
    streams
        .iter()
        .map(|(_, _, kind)| {
            let slot = match kind {
                StreamKind::Video => 0,
                StreamKind::Audio => 1,
                StreamKind::Subtitle => 2,
                StreamKind::Attachment => return None,
            };
            let found = tracks
                .iter()
                .filter(|(_, k)| k == kind)
                .nth(used[slot])
                .map(|(t, _)| *t);
            used[slot] += 1;
            found
        })
        .collect()
}

// ---------- track normalization ----------

fn video_level(codec: &str, level: i64) -> String {
    match codec {
        "hevc" => format!("{:.1}", level as f64 / 30.0),
        "h264" => format!("{:.1}", level as f64 / 10.0),
        _ => level.to_string(),
    }
}

fn bit_depth(ff: &Value, mi: Option<&Value>) -> Option<i16> {
    if let Some(n) = int(ff, "bits_per_raw_sample") {
        return Some(n as i16);
    }
    if let Some(pix) = s(ff, "pix_fmt") {
        for depth in [16, 12, 10] {
            if pix.contains(&depth.to_string()) {
                return Some(depth);
            }
        }
        if pix.starts_with("yuv") || pix.starts_with("nv") || pix.starts_with("gray") {
            return Some(8);
        }
    }
    mi.and_then(|m| int(m, "BitDepth")).map(|n| n as i16)
}

fn chroma(ff: &Value, mi: Option<&Value>) -> Option<String> {
    // MediaInfo sometimes adds a refinement ("4:2:0 (Type 2)"): the chroma subsampling alone is enough
    if let Some(c) = mi.and_then(|m| s(m, "ChromaSubsampling")) {
        let c = c.split_whitespace().next().unwrap_or(c);
        return Some(c.chars().take(16).collect());
    }
    let pix = s(ff, "pix_fmt")?;
    ["420", "422", "444"]
        .iter()
        .find(|c| pix.contains(*c))
        .map(|c| format!("{}:{}:{}", &c[0..1], &c[1..2], &c[2..3]))
}

fn scan_type(ff: &Value, mi: Option<&Value>) -> Option<String> {
    if let Some(t) = mi.and_then(|m| s(m, "ScanType")) {
        return match t.to_ascii_lowercase().as_str() {
            "progressive" => Some("progressive".into()),
            "mbaff" => Some("mbaff".into()),
            "interlaced" => Some("interlaced".into()),
            _ => None,
        };
    }
    match s(ff, "field_order")? {
        "progressive" => Some("progressive".into()),
        "tt" | "bb" | "tb" | "bt" => Some("interlaced".into()),
        _ => None,
    }
}

fn side_data<'a>(ff: &'a Value, kind: &str) -> Option<&'a Value> {
    ff.get("side_data_list")?
        .as_array()?
        .iter()
        .find(|d| contains_ci(s(d, "side_data_type"), kind))
}

fn normalize_video(out: &mut StreamInfo, ff: &Value, mi: Option<&Value>) {
    out.width = int(ff, "width").map(|n| n as i32);
    out.height = int(ff, "height").map(|n| n as i32);
    out.frame_rate = rate(ff, "avg_frame_rate").or_else(|| rate(ff, "r_frame_rate"));
    out.is_vfr = mi
        .and_then(|m| s(m, "FrameRate_Mode"))
        .map(|m| m.eq_ignore_ascii_case("VFR"));
    out.bit_depth = bit_depth(ff, mi);
    out.chroma = chroma(ff, mi);
    out.scan_type = scan_type(ff, mi);
    out.color_primaries = s(ff, "color_primaries").map(str::to_owned);
    out.color_transfer = s(ff, "color_transfer").map(str::to_owned);
    out.color_matrix = s(ff, "color_space").map(str::to_owned);
    if out.level.is_none() {
        out.level = int(ff, "level").map(|l| video_level(&out.codec, l));
    }

    let hdr_format = mi.and_then(|m| s(m, "HDR_Format"));
    let hdr_compat = mi.and_then(|m| s(m, "HDR_Format_Compatibility"));
    let transfer = out.color_transfer.as_deref();
    let mut formats = Vec::new();

    // Dolby Vision: the ffprobe configuration record, otherwise MediaInfo
    let dovi = side_data(ff, "DOVI configuration record");
    if dovi.is_some() || contains_ci(hdr_format, "Dolby Vision") {
        formats.push(HdrFormat::Dv);
        if let Some(d) = dovi {
            out.dv_profile = d
                .get("dv_profile")
                .and_then(Value::as_i64)
                .map(|n| n as i16);
            out.dv_level = d.get("dv_level").and_then(Value::as_i64).map(|n| n as i16);
            out.dv_bl_compat = d
                .get("dv_bl_signal_compatibility_id")
                .and_then(Value::as_i64)
                .map(|n| n as i16);
            out.dv_has_el = d
                .get("el_present_flag")
                .and_then(Value::as_i64)
                .map(|n| n == 1);
        } else if let Some(m) = mi {
            // "dvhe.07 / ..." → 7, "06 / ..." → 6
            let first = |key| tokens(s(m, key)).first().map(|t| t.to_string());
            out.dv_profile = first("HDR_Format_Profile")
                .and_then(|p| p.rsplit('.').next().and_then(|n| n.parse().ok()));
            out.dv_level = first("HDR_Format_Level").and_then(|l| l.parse().ok());
            out.dv_has_el = first("HDR_Format_Settings").map(|st| st.contains("EL"));
            out.dv_bl_compat = tokens(hdr_compat).first().and_then(|c| match *c {
                "HDR10" => Some(1),
                "SDR" => Some(2),
                "HLG" => Some(4),
                "Blu-ray" => Some(6),
                _ => None,
            });
        }
    }
    if transfer == Some("smpte2084")
        || contains_ci(hdr_compat, "HDR10")
        || contains_ci(hdr_format, "SMPTE ST 2086")
    {
        formats.push(HdrFormat::Hdr10);
    }
    if contains_ci(hdr_format, "SMPTE ST 2094 App 4")
        || contains_ci(hdr_compat, "HDR10+")
        || side_data(ff, "SMPTE2094-40").is_some()
    {
        formats.push(HdrFormat::Hdr10plus);
    }
    if transfer == Some("arib-std-b67")
        || contains_ci(hdr_format, "HLG")
        || contains_ci(hdr_compat, "HLG")
    {
        formats.push(HdrFormat::Hlg);
    }
    formats.sort();
    formats.dedup();
    out.hdr_formats = formats;

    if let Some(m) = mi {
        let primaries = s(m, "MasteringDisplay_ColorPrimaries");
        let luminance = s(m, "MasteringDisplay_Luminance");
        out.mastering_display = match (primaries, luminance) {
            (Some(p), Some(l)) => Some(format!("{p}, {l}")),
            (Some(x), None) | (None, Some(x)) => Some(x.to_owned()),
            _ => None,
        };
        out.max_cll = int(m, "MaxCLL").map(|n| n as i32);
        out.max_fall = int(m, "MaxFALL").map(|n| n as i32);
    }
    if out.max_cll.is_none()
        && let Some(cll) = side_data(ff, "Content light level")
    {
        out.max_cll = int(cll, "max_content").map(|n| n as i32);
        out.max_fall = int(cll, "max_average").map(|n| n as i32);
    }
}

const LOSSLESS: &[&str] = &["truehd", "mlp", "flac", "alac"];

fn normalize_audio(out: &mut StreamInfo, ff: &Value, mi: Option<&Value>) {
    out.channels = int(ff, "channels").map(|n| n as i16);
    out.channel_layout = s(ff, "channel_layout").map(str::to_owned);
    out.sample_rate = int(ff, "sample_rate").map(|n| n as i32);
    out.audio_bit_depth = int(ff, "bits_per_raw_sample")
        .or_else(|| mi.and_then(|m| int(m, "BitDepth")))
        .map(|n| n as i16);

    let commercial = out.codec_commercial.as_deref();
    let ff_profile = s(ff, "profile");
    let mi_profile = tokens(mi.and_then(|m| s(m, "Format_Profile")));
    let features = mi.and_then(|m| s(m, "Format_AdditionalFeatures"));

    out.spatial = if contains_ci(commercial, "Atmos")
        || contains_ci(features, "JOC")
        || contains_ci(features, "16-ch")
    {
        Spatial::Atmos
    } else if contains_ci(commercial, "DTS:X")
        || contains_ci(ff_profile, "DTS:X")
        || mi_profile.contains(&"X")
        || tokens(features).contains(&"X")
        || features.is_some_and(|f| f.split_whitespace().any(|t| t == "X"))
    {
        Spatial::Dtsx
    } else if contains_ci(commercial, "Auro") {
        Spatial::Auro3d
    } else {
        Spatial::None
    };

    let dts_ma = out.codec == "dts"
        && (contains_ci(ff_profile, "DTS-HD MA")
            || mi_profile.contains(&"MA")
            || contains_ci(commercial, "Master Audio")
            || contains_ci(features, "XLL"));
    out.is_lossless =
        Some(LOSSLESS.contains(&out.codec.as_str()) || out.codec.starts_with("pcm_") || dts_ma);
}

const TEXT_SUBTITLES: &[&str] = &["subrip", "srt", "ass", "ssa", "webvtt", "mov_text", "text"];

fn normalize_subtitle(out: &mut StreamInfo, ff: &Value, mi: Option<&Value>) {
    out.is_text = Some(TEXT_SUBTITLES.contains(&out.codec.as_str()));
    let title = out.title.as_deref().unwrap_or_default().to_lowercase();
    let title_sdh = title
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w == "sdh" || w == "cc")
        || title.contains("neslyšící")
        || title.contains("hearing impaired");
    out.is_sdh = flag(ff, "hearing_impaired")
        || flag(ff, "captions")
        || mi
            .and_then(|m| s(m, "HearingImpaired"))
            .is_some_and(|v| v.eq_ignore_ascii_case("yes"))
        || title_sdh;
    out.element_count = mi
        .and_then(|m| int(m, "ElementCount"))
        .or_else(|| tag(ff, "NUMBER_OF_FRAMES").and_then(|n| n.parse().ok()))
        .map(|n| n as i32);
}

fn normalize_stream(index: usize, kind: StreamKind, ff: &Value, mi: Option<&Value>) -> StreamInfo {
    let codec = s(ff, "codec_name")
        .map(str::to_owned)
        .or_else(|| tag(ff, "mimetype").map(str::to_owned))
        .unwrap_or_else(|| "unknown".into());
    let mi_profile = mi.and_then(|m| s(m, "Format_Profile"));
    let title = tag(ff, "title")
        .map(str::to_owned)
        .or_else(|| mi.and_then(|m| s(m, "Title")).map(str::to_owned));
    let mut out = StreamInfo {
        stream_index: index as i32,
        kind: Some(kind),
        codec_commercial: mi
            .and_then(|m| s(m, "Format_Commercial_IfAny").or_else(|| s(m, "Format_Commercial")))
            .map(str::to_owned),
        profile: mi_profile.or_else(|| s(ff, "profile")).map(str::to_owned),
        level: mi.and_then(|m| s(m, "Format_Level")).map(str::to_owned),
        bitrate: mi
            .and_then(|m| int(m, "BitRate"))
            .or_else(|| int(ff, "bit_rate"))
            .or_else(|| tag(ff, "BPS").and_then(|b| b.parse().ok())),
        language: tag(ff, "language")
            .and_then(lang::normalize)
            .or_else(|| mi.and_then(|m| s(m, "Language")).and_then(lang::normalize)),
        is_default: flag(ff, "default"),
        is_forced: flag(ff, "forced")
            || mi
                .and_then(|m| s(m, "Forced"))
                .is_some_and(|f| f.eq_ignore_ascii_case("yes")),
        is_commentary: flag(ff, "comment") || {
            let t = title.as_deref().unwrap_or_default().to_lowercase();
            t.contains("commentary") || t.contains("komentář")
        },
        title,
        codec,
        ..Default::default()
    };
    match kind {
        StreamKind::Video => normalize_video(&mut out, ff, mi),
        StreamKind::Audio => normalize_audio(&mut out, ff, mi),
        StreamKind::Subtitle => normalize_subtitle(&mut out, ff, mi),
        StreamKind::Attachment => {}
    }
    out
}

/// A subtitle track with the same language as another and with fewer than 15 % of the subtitles is suggested as forced.
fn suggest_forced(streams: &[StreamInfo]) -> Vec<i32> {
    let subs: Vec<&StreamInfo> = streams
        .iter()
        .filter(|s| s.kind() == StreamKind::Subtitle)
        .collect();
    subs.iter()
        .filter(|s| !s.is_forced)
        .filter(|s| {
            let (Some(lang), Some(count)) = (&s.language, s.element_count) else {
                return false;
            };
            subs.iter().any(|o| {
                o.stream_index != s.stream_index
                    && o.language.as_ref() == Some(lang)
                    && o.element_count
                        .is_some_and(|c| (count as f64) < 0.15 * c as f64)
            })
        })
        .map(|s| s.stream_index)
        .collect()
}

fn container(format_name: Option<&str>, file_name: Option<&str>) -> Option<String> {
    let ext = file_name
        .and_then(|f| f.rsplit_once('.'))
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    let format = format_name?;
    let c = if format.contains("matroska") {
        if ext == "webm" { "webm" } else { "mkv" }
    } else if format.starts_with("mov") {
        match ext.as_str() {
            "mov" => "mov",
            "m4v" => "m4v",
            _ => "mp4",
        }
    } else if format == "mpegts" {
        if ext == "m2ts" || ext == "mts" {
            "m2ts"
        } else {
            "ts"
        }
    } else if format == "asf" {
        "wmv"
    } else if format.starts_with("mpeg") {
        "mpg"
    } else {
        format.split(',').next()?
    };
    Some(c.to_owned())
}

/// Processes the raw outputs. `file_name` helps distinguish containers with the same format (mkv/webm, mp4/mov).
pub fn analyze(
    ffprobe: &Value,
    mediainfo: Option<&Value>,
    file_name: Option<&str>,
) -> Result<Analysis, AnalysisError> {
    let raw: Vec<(usize, &Value, StreamKind)> = ffprobe
        .get("streams")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .enumerate()
                .filter_map(|(pos, st)| {
                    let index = st
                        .get("index")
                        .and_then(Value::as_u64)
                        .map_or(pos, |i| i as usize);
                    ff_kind(st).map(|k| (index, st, k))
                })
                .collect()
        })
        .unwrap_or_default();
    if raw.is_empty() {
        return Err(AnalysisError::NoStreams);
    }

    let mut warnings = Vec::new();
    if mediainfo.is_none() {
        warnings.push("mediainfo_unavailable".to_owned());
    }
    let paired = pair(&raw, mediainfo, &mut warnings);
    let streams: Vec<StreamInfo> = raw
        .iter()
        .zip(paired)
        .map(|((index, ff, kind), mi)| normalize_stream(*index, *kind, ff, mi))
        .collect();

    let format = ffprobe.get("format").cloned().unwrap_or_default();
    Ok(Analysis {
        container: container(s(&format, "format_name"), file_name),
        duration_ms: num(&format, "duration")
            .map(|d| (d * 1000.0).round() as i64)
            .filter(|d| *d > 0),
        bitrate: int(&format, "bit_rate"),
        chapters_count: ffprobe
            .get("chapters")
            .and_then(Value::as_array)
            .map_or(0, |c| c.len() as i16),
        suggested_forced: suggest_forced(&streams),
        streams,
        warnings,
    })
}

#[cfg(test)]
mod tests;
