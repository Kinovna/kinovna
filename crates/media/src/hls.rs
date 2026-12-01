//! HLS remux and audio transcode (server specification 5.12): the ffmpeg command, master playlist
//! and URI signing in playlists. No I/O, fully tested.

use kinovna_extensions::source::FfmpegInput;

pub const MASTER: &str = "master.m3u8";
pub const INDEX: &str = "index.m3u8";
pub const INIT: &str = "init.mp4";
const SEGMENT_PREFIX: &str = "seg_";
const SEGMENT_SUFFIX: &str = ".m4s";

/// Audio in the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlsAudio {
    None,
    /// Track unchanged.
    Copy {
        stream: i32,
    },
    /// Generated compatible track (second input).
    Sidecar {
        path: String,
    },
    Encode {
        stream: i32,
        codec: String,
        bitrate_kbps: i32,
        channels: i32,
    },
}

#[derive(Debug, Clone)]
pub struct HlsJob {
    pub input: FfmpegInput,
    pub audio: HlsAudio,
    pub video_codec: Option<String>,
    /// Keep Dolby Vision (the `dvcC` box requires `-strict unofficial`).
    pub dolby_vision: bool,
    pub start_ms: i64,
    pub segment_seconds: i64,
}

fn seconds(ms: i64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

/// ffmpeg arguments (without the program). The output is written to the current directory of the process.
pub fn ffmpeg_args(job: &HlsJob) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-loglevel", "error", "-y"]
        .map(str::to_owned)
        .to_vec();
    let seek = |a: &mut Vec<String>| {
        if job.start_ms > 0 {
            a.extend(["-ss".to_owned(), seconds(job.start_ms)]);
        }
    };
    seek(&mut a);
    a.extend(job.input.pre_input_args.iter().cloned());
    a.extend(["-i".to_owned(), job.input.input.clone()]);
    if let HlsAudio::Sidecar { path } = &job.audio {
        seek(&mut a);
        a.extend(["-i".to_owned(), path.clone()]);
    }
    if job.video_codec.is_some() {
        a.extend(["-map", "0:v:0"].map(str::to_owned));
    }
    match &job.audio {
        HlsAudio::None => {}
        HlsAudio::Copy { stream } | HlsAudio::Encode { stream, .. } => {
            a.extend(["-map".to_owned(), format!("0:{stream}")]);
        }
        HlsAudio::Sidecar { .. } => a.extend(["-map", "1:a:0"].map(str::to_owned)),
    }
    if let Some(codec) = &job.video_codec {
        a.extend(["-c:v", "copy"].map(str::to_owned));
        if codec == "hevc" {
            // Apple plays HEVC in fMP4 only with the hvc1 tag
            a.extend(["-tag:v", "hvc1"].map(str::to_owned));
        }
        if job.dolby_vision {
            a.extend(["-strict", "unofficial"].map(str::to_owned));
        }
    }
    match &job.audio {
        HlsAudio::None => {}
        HlsAudio::Copy { .. } | HlsAudio::Sidecar { .. } => {
            a.extend(["-c:a", "copy"].map(str::to_owned));
        }
        HlsAudio::Encode {
            codec,
            bitrate_kbps,
            channels,
            ..
        } => a.extend([
            "-c:a".to_owned(),
            codec.clone(),
            "-b:a".to_owned(),
            format!("{bitrate_kbps}k"),
            "-ac".to_owned(),
            channels.to_string(),
        ]),
    }
    a.extend(
        [
            "-sn",
            "-dn",
            "-max_muxing_queue_size",
            "1024",
            "-f",
            "hls",
            "-hls_time",
        ]
        .map(str::to_owned),
    );
    a.push(job.segment_seconds.max(1).to_string());
    a.extend(
        [
            "-hls_segment_type",
            "fmp4",
            "-hls_playlist_type",
            "event",
            "-hls_flags",
            "independent_segments+temp_file",
            "-hls_fmp4_init_filename",
            INIT,
            "-hls_segment_filename",
            "seg_%05d.m4s",
            INDEX,
        ]
        .map(str::to_owned),
    );
    a
}

/// Name of a segment or init file that the client may request (protection against traversal).
pub fn is_media_file(name: &str) -> bool {
    name == INIT || segment_index(name).is_some()
}

pub fn segment_index(name: &str) -> Option<u32> {
    let digits = name
        .strip_prefix(SEGMENT_PREFIX)?
        .strip_suffix(SEGMENT_SUFFIX)?;
    (digits.len() == 5 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

/// Appends `query` to all URIs in a playlist (players do not carry over the parent query).
pub fn sign_playlist(text: &str, query: &str) -> String {
    let mut out = String::with_capacity(text.len() + 64);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            out.push_str(line);
        } else if let Some(rest) = trimmed.strip_prefix("#EXT-X-MAP:") {
            out.push_str("#EXT-X-MAP:");
            out.push_str(&sign_uri_attribute(rest, query));
        } else if trimmed.starts_with('#') {
            out.push_str(line);
        } else {
            out.push_str(trimmed);
            out.push(if trimmed.contains('?') { '&' } else { '?' });
            out.push_str(query);
        }
        out.push('\n');
    }
    out
}

fn sign_uri_attribute(attrs: &str, query: &str) -> String {
    match attrs.find("URI=\"") {
        Some(start) => {
            let value_start = start + 5;
            match attrs[value_start..].find('"') {
                Some(len) => {
                    let end = value_start + len;
                    format!("{}?{query}{}", &attrs[..end], &attrs[end..])
                }
                None => attrs.to_owned(),
            }
        }
        None => attrs.to_owned(),
    }
}

// ---------- master playlist ----------

/// Output description for `#EXT-X-STREAM-INF`.
#[derive(Debug, Clone, Default)]
pub struct StreamInfo {
    pub video_codec: Option<String>,
    pub profile: Option<String>,
    pub level: Option<String>,
    pub bit_depth: Option<i32>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    /// HDR of the output according to the plan (`hdr10`, `hdr10plus`, `hlg`, `dv`).
    pub hdr: Option<String>,
    pub dv_profile: Option<i32>,
    pub dv_level: Option<i32>,
    pub dv_bl_compat: Option<i32>,
    pub audio_codec: Option<String>,
    /// b/s of the whole output.
    pub bandwidth: i64,
}

fn h264_codec(profile: Option<&str>, level: Option<&str>) -> String {
    let idc = match profile.unwrap_or("High").to_ascii_lowercase().as_str() {
        "baseline" | "constrained baseline" => "42",
        "main" => "4D",
        "high 10" | "high 10 intra" => "6E",
        "high 4:2:2" | "high 4:2:2 intra" => "7A",
        "high 4:4:4 predictive" => "F4",
        _ => "64",
    };
    let level = level
        .and_then(|l| l.parse::<f64>().ok())
        .map_or(40, |l| (l * 10.0).round() as u32);
    format!("avc1.{idc}00{level:02X}")
}

fn hevc_level(level: Option<&str>) -> u32 {
    level
        .and_then(|l| l.parse::<f64>().ok())
        .map_or(150, |l| (l * 30.0).round() as u32)
}

fn hevc_codec(profile: Option<&str>, level: Option<&str>, bit_depth: Option<i32>) -> String {
    let main10 = profile.is_some_and(|p| p.contains("10")) || bit_depth.unwrap_or(8) > 8;
    let (p, compat) = if main10 { (2, 4) } else { (1, 6) };
    format!("hvc1.{p}.{compat}.L{}.B0", hevc_level(level))
}

fn av1_codec(level: Option<&str>, bit_depth: Option<i32>) -> String {
    let level: u32 = level.and_then(|l| l.parse().ok()).unwrap_or(8);
    format!("av01.0.{level:02}M.{:02}", bit_depth.unwrap_or(8))
}

pub fn audio_codec_string(codec: &str) -> Option<&'static str> {
    Some(match codec {
        "aac" => "mp4a.40.2",
        "mp3" => "mp4a.40.34",
        "ac3" => "ac-3",
        "eac3" => "ec-3",
        "flac" => "fLaC",
        "opus" => "Opus",
        "alac" => "alac",
        "dts" => "dtsc",
        "truehd" => "mlpa",
        _ => return None,
    })
}

fn video_codec_string(info: &StreamInfo) -> Option<String> {
    let profile = info.profile.as_deref();
    let level = info.level.as_deref();
    Some(match info.video_codec.as_deref()? {
        "h264" => h264_codec(profile, level),
        "hevc" if info.hdr.as_deref() == Some("dv") && info.dv_bl_compat == Some(0) => {
            // DV without a compatible base layer (profile 5)
            format!(
                "dvh1.{:02}.{:02}",
                info.dv_profile.unwrap_or(5),
                info.dv_level.unwrap_or(6)
            )
        }
        "hevc" => hevc_codec(profile, level, info.bit_depth),
        "av1" => av1_codec(level, info.bit_depth),
        _ => return None,
    })
}

/// `SUPPLEMENTAL-CODECS` for DV with a compatible base layer (profile 8.1, 8.4).
fn supplemental_codecs(info: &StreamInfo) -> Option<String> {
    if info.hdr.as_deref() != Some("dv") || info.video_codec.as_deref() != Some("hevc") {
        return None;
    }
    let brand = match info.dv_bl_compat? {
        1 | 6 => "db1p",
        4 => "db4h",
        _ => return None,
    };
    Some(format!(
        "dvh1.{:02}.{:02}/{brand}",
        info.dv_profile.unwrap_or(8),
        info.dv_level.unwrap_or(6)
    ))
}

fn video_range(info: &StreamInfo) -> &'static str {
    match info.hdr.as_deref() {
        Some("hdr10" | "hdr10plus") => "PQ",
        Some("hlg") => "HLG",
        Some("dv") => match info.dv_bl_compat {
            Some(4) => "HLG",
            Some(2) => "SDR",
            _ => "PQ",
        },
        _ => "SDR",
    }
}

/// Master playlist with one variant pointing to `index_uri`.
pub fn master_playlist(info: &StreamInfo, index_uri: &str) -> String {
    let mut attrs = vec![format!("BANDWIDTH={}", info.bandwidth.max(1))];
    let video = video_codec_string(info);
    let audio = info.audio_codec.as_deref().and_then(audio_codec_string);
    // unknown codec: better without CODECS than with a wrong one (the player would drop the variant)
    let video_known = info.video_codec.is_none() || video.is_some();
    let audio_known = info.audio_codec.is_none() || audio.is_some();
    if video_known && audio_known {
        let codecs: Vec<String> = video.into_iter().chain(audio.map(str::to_owned)).collect();
        if !codecs.is_empty() {
            attrs.push(format!("CODECS=\"{}\"", codecs.join(",")));
        }
    }
    if let (Some(w), Some(h)) = (info.width, info.height) {
        attrs.push(format!("RESOLUTION={w}x{h}"));
    }
    if info.video_codec.is_some() {
        attrs.push(format!("VIDEO-RANGE={}", video_range(info)));
    }
    if let Some(sup) = supplemental_codecs(info) {
        attrs.push(format!("SUPPLEMENTAL-CODECS=\"{sup}\""));
    }
    format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-STREAM-INF:{}\n{index_uri}\n",
        attrs.join(",")
    )
}

/// Number of finished segments in a playlist.
pub fn segment_count(playlist: &str) -> usize {
    playlist
        .lines()
        .filter(|l| {
            let l = l.trim();
            !l.is_empty() && !l.starts_with('#')
        })
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(audio: HlsAudio) -> HlsJob {
        HlsJob {
            input: FfmpegInput {
                input: "/media/film.mkv".into(),
                pre_input_args: Vec::new(),
                is_network: false,
            },
            audio,
            video_codec: Some("hevc".into()),
            dolby_vision: false,
            start_ms: 0,
            segment_seconds: 6,
        }
    }

    fn joined(args: &[String]) -> String {
        args.join(" ")
    }

    #[test]
    fn remux_copies_video_and_audio() {
        let a = joined(&ffmpeg_args(&job(HlsAudio::Copy { stream: 2 })));
        assert!(a.contains(
            "-i /media/film.mkv -map 0:v:0 -map 0:2 -c:v copy -tag:v hvc1 -c:a copy -sn -dn"
        ));
        assert!(a.contains("-f hls -hls_time 6 -hls_segment_type fmp4 -hls_playlist_type event"));
        assert!(a.ends_with(
            "-hls_fmp4_init_filename init.mp4 -hls_segment_filename seg_%05d.m4s index.m3u8"
        ));
        assert!(!a.contains("-ss"));
        assert!(!a.contains("-strict"));
    }

    #[test]
    fn transcode_sets_codec_bitrate_and_channels() {
        let a = joined(&ffmpeg_args(&job(HlsAudio::Encode {
            stream: 1,
            codec: "eac3".into(),
            bitrate_kbps: 640,
            channels: 6,
        })));
        assert!(a.contains("-map 0:1"));
        assert!(a.contains("-c:a eac3 -b:a 640k -ac 6"));
    }

    #[test]
    fn sidecar_is_a_second_input_and_seek_applies_to_both() {
        let mut j = job(HlsAudio::Sidecar {
            path: "/data/audio/x.mka".into(),
        });
        j.start_ms = 61_500;
        let a = joined(&ffmpeg_args(&j));
        assert!(a.contains("-ss 61.500 -i /media/film.mkv -ss 61.500 -i /data/audio/x.mka"));
        assert!(a.contains("-map 0:v:0 -map 1:a:0"));
    }

    #[test]
    fn network_input_keeps_pre_input_args_and_dv_is_strict() {
        let mut j = job(HlsAudio::Copy { stream: 1 });
        j.input.pre_input_args = vec!["-reconnect".into(), "1".into()];
        j.dolby_vision = true;
        j.start_ms = 5000;
        let a = joined(&ffmpeg_args(&j));
        assert!(a.contains("-ss 5.000 -reconnect 1 -i /media/film.mkv"));
        assert!(a.contains("-tag:v hvc1 -strict unofficial"));
    }

    #[test]
    fn h264_has_no_hvc1_tag() {
        let mut j = job(HlsAudio::None);
        j.video_codec = Some("h264".into());
        let a = joined(&ffmpeg_args(&j));
        assert!(!a.contains("hvc1"));
        assert!(!a.contains("-c:a"));
    }

    #[test]
    fn media_file_names_are_strict() {
        assert!(is_media_file("init.mp4"));
        assert!(is_media_file("seg_00012.m4s"));
        assert_eq!(segment_index("seg_00012.m4s"), Some(12));
        for bad in [
            "../secrets.json",
            "seg_1.m4s",
            "seg_00012.m4s.tmp",
            "index.m3u8",
            "seg_0001a.m4s",
        ] {
            assert!(!is_media_file(bad), "{bad}");
        }
    }

    #[test]
    fn playlist_uris_get_the_signature() {
        let text = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:6.0,\nseg_00000.m4s\n#EXTINF:6.0,\nseg_00001.m4s\n#EXT-X-ENDLIST\n";
        let signed = sign_playlist(text, "uid=1&exp=2&sig=x");
        assert!(signed.contains("#EXT-X-MAP:URI=\"init.mp4?uid=1&exp=2&sig=x\""));
        assert!(signed.contains("\nseg_00000.m4s?uid=1&exp=2&sig=x\n"));
        assert!(signed.contains("#EXT-X-ENDLIST"));
        assert_eq!(segment_count(text), 2);
    }

    #[test]
    fn master_playlist_describes_codecs_and_range() {
        let info = StreamInfo {
            video_codec: Some("hevc".into()),
            profile: Some("Main 10".into()),
            level: Some("5.1".into()),
            bit_depth: Some(10),
            width: Some(3840),
            height: Some(2160),
            hdr: Some("hdr10".into()),
            audio_codec: Some("eac3".into()),
            bandwidth: 25_000_000,
            ..Default::default()
        };
        let m = master_playlist(&info, "index.m3u8?sig=1");
        assert!(m.contains("BANDWIDTH=25000000,CODECS=\"hvc1.2.4.L153.B0,ec-3\",RESOLUTION=3840x2160,VIDEO-RANGE=PQ"));
        assert!(m.ends_with("index.m3u8?sig=1\n"));
    }

    #[test]
    fn h264_and_dolby_vision_codec_strings() {
        assert_eq!(h264_codec(Some("High"), Some("4.1")), "avc1.640029");
        assert_eq!(h264_codec(Some("Main"), Some("3.1")), "avc1.4D001F");
        let dv8 = StreamInfo {
            video_codec: Some("hevc".into()),
            bit_depth: Some(10),
            level: Some("5.1".into()),
            hdr: Some("dv".into()),
            dv_profile: Some(8),
            dv_level: Some(6),
            dv_bl_compat: Some(1),
            audio_codec: Some("aac".into()),
            bandwidth: 1,
            ..Default::default()
        };
        let m = master_playlist(&dv8, "index.m3u8");
        assert!(m.contains("CODECS=\"hvc1.2.4.L153.B0,mp4a.40.2\""));
        assert!(m.contains("VIDEO-RANGE=PQ,SUPPLEMENTAL-CODECS=\"dvh1.08.06/db1p\""));
        let dv5 = StreamInfo {
            dv_profile: Some(5),
            dv_bl_compat: Some(0),
            ..dv8
        };
        assert!(master_playlist(&dv5, "i").contains("CODECS=\"dvh1.05.06,mp4a.40.2\""));
    }

    #[test]
    fn unknown_codec_omits_codecs_attribute() {
        let info = StreamInfo {
            video_codec: Some("vp9".into()),
            audio_codec: Some("aac".into()),
            bandwidth: 1,
            ..Default::default()
        };
        assert!(!master_playlist(&info, "i").contains("CODECS"));
    }
}
