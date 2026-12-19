//! File summary (denormalized `media_files` columns) and badges for clients (server specification 5.6).

use serde::{Deserialize, Serialize};

use super::{HdrFormat, Spatial, StreamInfo, StreamKind};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FileSummary {
    /// `sd`, `720p`, `1080p`, `1440p`, `2160p`, `4320p`
    pub resolution_class: Option<String>,
    pub video_codec: Option<String>,
    pub hdr_formats: Vec<HdrFormat>,
    pub dv_profile: Option<i16>,
    /// E.g. "TrueHD Atmos 7.1", "DTS-HD MA 5.1".
    pub best_audio: Option<String>,
    pub has_atmos: bool,
    pub has_dtsx: bool,
    pub has_lossless_audio: bool,
    pub audio_languages: Vec<String>,
    pub subtitle_languages: Vec<String>,
    pub chapters_count: i16,
}

/// Resolution class by width (because of 2.39:1 movies, which have a smaller height).
pub fn resolution_class(width: i32) -> &'static str {
    match width {
        w if w >= 6000 => "4320p",
        w if w >= 3200 => "2160p",
        w if w >= 2400 => "1440p",
        w if w >= 1800 => "1080p",
        w if w >= 1200 => "720p",
        _ => "sd",
    }
}

/// "7.1", "5.1", "2.0" by layout or channel count.
pub fn channels_label(stream: &StreamInfo) -> Option<String> {
    if let Some(layout) = &stream.channel_layout {
        let base = layout.split('(').next().unwrap_or(layout).trim();
        match base {
            "mono" => return Some("1.0".into()),
            "stereo" => return Some("2.0".into()),
            l if l.split('.').count() == 2 && l.split('.').all(|p| p.parse::<u8>().is_ok()) => {
                return Some(l.to_owned());
            }
            _ => {}
        }
    }
    let n = stream.channels?;
    Some(match n {
        1 => "1.0".into(),
        2 => "2.0".into(),
        3 => "2.1".into(),
        6 => "5.1".into(),
        7 => "6.1".into(),
        8 => "7.1".into(),
        n => format!("{n}ch"),
    })
}

/// Display name of an audio format.
pub fn audio_format_name(stream: &StreamInfo) -> String {
    let atmos = stream.spatial == Spatial::Atmos;
    let profile = stream.profile.as_deref().unwrap_or_default();
    let commercial = stream.codec_commercial.as_deref().unwrap_or_default();
    let name = match stream.codec.as_str() {
        "truehd" | "mlp" => "TrueHD".to_owned(),
        "eac3" => "EAC3".to_owned(),
        "ac3" => "AC3".to_owned(),
        "dts" if stream.spatial == Spatial::Dtsx => "DTS:X".to_owned(),
        "dts" if stream.is_lossless == Some(true) => "DTS-HD MA".to_owned(),
        "dts" if profile.contains("HRA") || commercial.contains("High Resolution") => {
            "DTS-HD HRA".to_owned()
        }
        "dts" if profile.contains("ES") => "DTS-ES".to_owned(),
        "dts" => "DTS".to_owned(),
        "aac" => "AAC".to_owned(),
        "flac" => "FLAC".to_owned(),
        "alac" => "ALAC".to_owned(),
        "opus" => "Opus".to_owned(),
        "vorbis" => "Vorbis".to_owned(),
        "mp3" => "MP3".to_owned(),
        "mp2" => "MP2".to_owned(),
        c if c.starts_with("pcm_") => "PCM".to_owned(),
        c => c.to_uppercase(),
    };
    let name = if atmos && matches!(stream.codec.as_str(), "truehd" | "mlp" | "eac3") {
        format!("{name} Atmos")
    } else if stream.spatial == Spatial::Auro3d {
        format!("{name} Auro-3D")
    } else {
        name
    };
    match channels_label(stream) {
        Some(ch) => format!("{name} {ch}"),
        None => name,
    }
}

fn push_unique(list: &mut Vec<String>, value: &Option<String>) {
    if let Some(v) = value
        && !list.contains(v)
    {
        list.push(v.clone());
    }
}

pub fn summarize(streams: &[StreamInfo], chapters_count: i16) -> FileSummary {
    let video = streams.iter().find(|s| s.kind() == StreamKind::Video);
    let audio: Vec<&StreamInfo> = streams
        .iter()
        .filter(|s| s.kind() == StreamKind::Audio)
        .collect();
    // priority: spatial audio > lossless > channel count; commentary last
    let best = audio.iter().max_by_key(|s| {
        (
            !s.is_commentary,
            s.spatial != Spatial::None,
            s.is_lossless == Some(true),
            s.channels.unwrap_or(0),
        )
    });
    let mut audio_languages = Vec::new();
    for s in &audio {
        push_unique(&mut audio_languages, &s.language);
    }
    let mut subtitle_languages = Vec::new();
    for s in streams.iter().filter(|s| s.kind() == StreamKind::Subtitle) {
        push_unique(&mut subtitle_languages, &s.language);
    }
    FileSummary {
        resolution_class: video
            .and_then(|v| v.width)
            .map(|w| resolution_class(w).to_owned()),
        video_codec: video.map(|v| v.codec.clone()),
        hdr_formats: video.map(|v| v.hdr_formats.clone()).unwrap_or_default(),
        dv_profile: video.and_then(|v| v.dv_profile),
        best_audio: best.map(|s| audio_format_name(s)),
        has_atmos: audio.iter().any(|s| s.spatial == Spatial::Atmos),
        has_dtsx: audio.iter().any(|s| s.spatial == Spatial::Dtsx),
        has_lossless_audio: audio.iter().any(|s| s.is_lossless == Some(true)),
        audio_languages,
        subtitle_languages,
        chapters_count,
    }
}

/// Version badges, e.g. `["4K", "DV P8", "HDR10+", "TrueHD Atmos 7.1", "CZ · EN audio", "CZ · SK · EN subtitles"]`.
pub fn badges(summary: &FileSummary) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(class) = &summary.resolution_class {
        out.push(
            match class.as_str() {
                "4320p" => "8K",
                "2160p" => "4K",
                "sd" => "SD",
                other => other,
            }
            .to_owned(),
        );
    }
    let hdr = &summary.hdr_formats;
    if hdr.contains(&HdrFormat::Dv) {
        out.push(
            summary
                .dv_profile
                .map_or("DV".to_owned(), |p| format!("DV P{p}")),
        );
    }
    if hdr.contains(&HdrFormat::Hdr10plus) {
        out.push("HDR10+".into());
    } else if hdr.contains(&HdrFormat::Hdr10) && !hdr.contains(&HdrFormat::Dv) {
        out.push("HDR10".into());
    }
    if hdr.contains(&HdrFormat::Hlg) {
        out.push("HLG".into());
    }
    if let Some(audio) = &summary.best_audio {
        out.push(audio.clone());
    }
    out.extend(languages_badge(&summary.audio_languages, "audio"));
    out.extend(languages_badge(&summary.subtitle_languages, "subtitles"));
    out
}

/// Languages listed in badges, in display order; others are only in the version's track list.
const BADGE_LANGUAGES: [(&str, &str); 3] = [("cze", "CZ"), ("slo", "SK"), ("eng", "EN")];

/// All main languages of the tracks in one badge (`CZ · SK · EN audio`), so it is clear without opening
/// the tracks which of them the version has, not only whether it has Czech (#55).
fn languages_badge(languages: &[String], kind: &str) -> Option<String> {
    let found: Vec<&str> = BADGE_LANGUAGES
        .iter()
        .filter(|(code, _)| languages.iter().any(|l| l == code))
        .map(|(_, label)| *label)
        .collect();
    (!found.is_empty()).then(|| format!("{} {kind}", found.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolution_classes_by_width() {
        assert_eq!(resolution_class(3840), "2160p");
        assert_eq!(resolution_class(3832), "2160p"); // 2.39:1 crop
        assert_eq!(resolution_class(1920), "1080p");
        assert_eq!(resolution_class(1916), "1080p");
        assert_eq!(resolution_class(1280), "720p");
        assert_eq!(resolution_class(720), "sd");
        assert_eq!(resolution_class(7680), "4320p");
    }

    #[test]
    fn channel_labels() {
        let st = |layout: Option<&str>, ch| StreamInfo {
            channel_layout: layout.map(str::to_owned),
            channels: ch,
            ..Default::default()
        };
        assert_eq!(
            channels_label(&st(Some("5.1(side)"), Some(6))).as_deref(),
            Some("5.1")
        );
        assert_eq!(
            channels_label(&st(Some("7.1"), Some(8))).as_deref(),
            Some("7.1")
        );
        assert_eq!(
            channels_label(&st(Some("stereo"), Some(2))).as_deref(),
            Some("2.0")
        );
        assert_eq!(
            channels_label(&st(Some("hexagonal"), Some(6))).as_deref(),
            Some("5.1")
        );
        assert_eq!(channels_label(&st(None, Some(8))).as_deref(), Some("7.1"));
    }
}
