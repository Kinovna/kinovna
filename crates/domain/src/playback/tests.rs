//! Table-driven tests of the decision engine (acceptance criterion S5: at least 30 scenarios).

use super::*;
use crate::profiles::{AudioCaps, builtin};

// --- input builders ---

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn video(codec: &str, w: i32, h: i32, depth: i32, hdr: &[&str]) -> VideoTrack {
    VideoTrack {
        codec: codec.into(),
        width: w,
        height: h,
        bit_depth: Some(depth),
        hdr: hdr.iter().map(|s| (*s).to_owned()).collect(),
        dv_profile: None,
        dv_bl_compat: None,
    }
}

fn dv(profile: i32, bl_compat: i32, hdr: &[&str]) -> VideoTrack {
    VideoTrack {
        dv_profile: Some(profile),
        dv_bl_compat: Some(bl_compat),
        ..video("hevc", 3840, 2160, 10, hdr)
    }
}

fn audio(index: i32, codec: &str, channels: i32, lang: &str) -> AudioTrack {
    AudioTrack {
        index,
        codec: codec.into(),
        channels: Some(channels),
        language: Some(lang.into()),
        ..Default::default()
    }
}

fn default(mut a: AudioTrack) -> AudioTrack {
    a.is_default = true;
    a
}

fn commentary(mut a: AudioTrack) -> AudioTrack {
    a.is_commentary = true;
    a
}

fn sub(index: i32, codec: &str, lang: &str) -> SubtitleTrack {
    SubtitleTrack {
        track: SubtitleRef::Embedded(index),
        codec: codec.into(),
        language: Some(lang.into()),
        title: None,
        is_forced: false,
        is_sdh: false,
        is_default: false,
    }
}

fn forced(mut s: SubtitleTrack) -> SubtitleTrack {
    s.is_forced = true;
    s
}

fn ext_sub(n: u128, codec: &str, lang: &str) -> SubtitleTrack {
    SubtitleTrack {
        track: SubtitleRef::External(id(n)),
        ..sub(0, codec, lang)
    }
}

fn file(n: u128, container: &str, v: VideoTrack, a: Vec<AudioTrack>) -> FileCandidate {
    FileCandidate {
        id: id(n),
        container: Some(container.into()),
        direct_ok: true,
        bitrate: Some(20_000_000),
        video: Some(v),
        audio: a,
        generated_audio: Vec::new(),
        subtitles: Vec::new(),
    }
}

fn hevc_hdr10_mkv(audio_tracks: Vec<AudioTrack>) -> FileCandidate {
    file(
        1,
        "mkv",
        video("hevc", 3840, 2160, 10, &["hdr10"]),
        audio_tracks,
    )
}

fn h264_mkv(audio_tracks: Vec<AudioTrack>) -> FileCandidate {
    file(1, "mkv", video("h264", 1920, 1080, 8, &[]), audio_tracks)
}

fn with_subs(mut f: FileCandidate, subs: Vec<SubtitleTrack>) -> FileCandidate {
    f.subtitles = subs;
    f
}

fn generated(mut f: FileCandidate, from: i32) -> FileCandidate {
    f.generated_audio.push(GeneratedAudio {
        id: id(900),
        derived_from_stream: from,
        codec: "eac3".into(),
        channels: 6,
    });
    f
}

fn not_seekable(mut f: FileCandidate) -> FileCandidate {
    f.direct_ok = false;
    f
}

fn profile(platform: &str) -> CapabilityProfile {
    builtin(platform).unwrap()
}

fn no_hls(mut p: CapabilityProfile) -> CapabilityProfile {
    p.delivery.hls = false;
    p
}

fn no_direct(mut p: CapabilityProfile) -> CapabilityProfile {
    p.delivery.direct = false;
    p
}

fn only_aac(mut p: CapabilityProfile) -> CapabilityProfile {
    p.audio = vec![AudioCaps {
        codec: "aac".into(),
        max_channels: 2,
    }];
    p
}

fn req() -> PlanRequest {
    PlanRequest {
        file_id: None,
        audio_stream: None,
        subtitle: SubtitleChoice::Auto,
        audio_languages: Vec::new(),
        subtitle_languages: Vec::new(),
        subtitle_rule: SubtitleRule::default(),
    }
}

fn langs(l: &[&str]) -> PlanRequest {
    PlanRequest {
        audio_languages: l.iter().map(|s| (*s).to_owned()).collect(),
        ..req()
    }
}

fn audio_req(stream: i32) -> PlanRequest {
    PlanRequest {
        audio_stream: Some(stream),
        ..req()
    }
}

fn sub_req(choice: SubtitleChoice) -> PlanRequest {
    PlanRequest {
        subtitle: choice,
        ..req()
    }
}

// --- expectations ---

#[derive(Default)]
struct Expect {
    method: Option<Method>,
    file: Option<u128>,
    hdr: Option<Option<&'static str>>,
    audio_stream: Option<i32>,
    audio_mode: Option<AudioMode>,
    audio_codec: Option<&'static str>,
    audio_channels: Option<i32>,
    reason: Option<&'static str>,
    /// `(index in the plan, available, delivery, format)`
    subtitle: Option<(usize, bool, SubtitleDelivery, &'static str)>,
    selected_subtitle: Option<Option<usize>>,
    playable: Option<(i32, Playable)>,
}

struct Case {
    name: &'static str,
    files: Vec<FileCandidate>,
    profile: CapabilityProfile,
    req: PlanRequest,
    policy: TranscodePolicy,
    expect: Expect,
}

fn case(
    name: &'static str,
    files: Vec<FileCandidate>,
    profile: CapabilityProfile,
    req: PlanRequest,
    expect: Expect,
) -> Case {
    Case {
        name,
        files,
        profile,
        req,
        policy: TranscodePolicy::default(),
        expect,
    }
}

fn check(c: &Case) {
    let p = plan(&c.files, &c.profile, &c.req, &c.policy)
        .unwrap_or_else(|| panic!("{}: no plan", c.name));
    let e = &c.expect;
    let ctx = || {
        format!(
            "{}: {:?} / {:?} / {:?}",
            c.name, p.method, p.audio, p.reasons
        )
    };
    if let Some(m) = e.method {
        assert_eq!(p.method, m, "{}", ctx());
    }
    if let Some(f) = e.file {
        assert_eq!(p.file_id, id(f), "{}", ctx());
    }
    if let Some(hdr) = e.hdr {
        assert_eq!(
            p.video.as_ref().and_then(|v| v.hdr.as_deref()),
            hdr,
            "{}",
            ctx()
        );
    }
    let a = p.audio.as_ref();
    if let Some(s) = e.audio_stream {
        assert_eq!(a.map(|a| a.source_stream), Some(s), "{}", ctx());
    }
    if let Some(mode) = e.audio_mode {
        assert_eq!(a.map(|a| a.mode), Some(mode), "{}", ctx());
    }
    if let Some(codec) = e.audio_codec {
        assert_eq!(a.map(|a| a.output_codec.as_str()), Some(codec), "{}", ctx());
    }
    if let Some(ch) = e.audio_channels {
        assert_eq!(a.and_then(|a| a.channels), Some(ch), "{}", ctx());
    }
    if let Some(r) = e.reason {
        assert!(
            p.reasons.iter().any(|x| x == r),
            "{}: missing reason {r}",
            ctx()
        );
    }
    if let Some((i, available, delivery, format)) = e.subtitle {
        let s = &p.subtitles[i];
        assert_eq!(
            (s.available, s.delivery, s.format.as_str()),
            (available, delivery, format),
            "{}: subtitle {i} {:?}",
            c.name,
            s.reason
        );
    }
    if let Some(selected) = e.selected_subtitle {
        assert_eq!(
            p.subtitles.iter().position(|s| s.selected),
            selected,
            "{}",
            c.name
        );
    }
    if let Some((stream, playable)) = e.playable {
        let o = p.audio_options.iter().find(|o| o.stream == stream).unwrap();
        assert_eq!(o.playable, playable, "{}", c.name);
    }
}

fn cases() -> Vec<Case> {
    use AudioMode::*;
    use Method::*;
    use SubtitleDelivery::{Embedded as Emb, External as Ext};
    vec![
        // --- direct ---
        case(
            "hevc hdr10 mkv eac3 on desktop plays direct",
            vec![hevc_hdr10_mkv(vec![audio(1, "eac3", 6, "eng")])],
            profile("linux"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hdr10")),
                audio_mode: Some(Copy),
                ..Default::default()
            },
        ),
        case(
            "dts and truehd play direct in movi-player",
            vec![hevc_hdr10_mkv(vec![
                audio(1, "truehd", 8, "eng"),
                audio(2, "dts", 6, "eng"),
            ])],
            profile("web"),
            req(),
            Expect {
                method: Some(Direct),
                audio_codec: Some("truehd"),
                ..Default::default()
            },
        ),
        case(
            "pcm matches the generic pcm capability",
            vec![h264_mkv(vec![audio(1, "pcm_s24le", 2, "eng")])],
            profile("windows"),
            req(),
            Expect {
                method: Some(Direct),
                audio_mode: Some(Copy),
                ..Default::default()
            },
        ),
        case(
            "file without audio plays direct",
            vec![h264_mkv(vec![])],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                ..Default::default()
            },
        ),
        case(
            "audio passthrough counts as supported",
            vec![h264_mkv(vec![audio(1, "eac3", 8, "eng")])],
            {
                let mut p = profile("webos");
                p.audio.retain(|a| a.codec != "eac3");
                p
            },
            req(),
            Expect {
                method: Some(Direct),
                audio_mode: Some(Copy),
                ..Default::default()
            },
        ),
        // --- video ---
        case(
            "unknown video codec is unsupported",
            vec![file(
                1,
                "mkv",
                video("vc1", 1920, 1080, 8, &[]),
                vec![audio(1, "ac3", 6, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("video_codec:vc1"),
                ..Default::default()
            },
        ),
        case(
            "8k on a 4k tv is unsupported",
            vec![file(
                1,
                "mkv",
                video("hevc", 7680, 4320, 10, &[]),
                vec![audio(1, "ac3", 6, "eng")],
            )],
            profile("webos"),
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("resolution:7680x4320"),
                ..Default::default()
            },
        ),
        case(
            "10-bit h264 exceeds tv bit depth",
            vec![file(
                1,
                "mkv",
                video("h264", 1920, 1080, 10, &[]),
                vec![audio(1, "aac", 2, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("bit_depth:10"),
                ..Default::default()
            },
        ),
        case(
            "hdr10 on an sdr-only profile is unsupported",
            vec![hevc_hdr10_mkv(vec![audio(1, "aac", 2, "eng")])],
            {
                let mut p = profile("tizen");
                p.video[0].hdr.clear();
                p
            },
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("hdr_format:hdr10"),
                ..Default::default()
            },
        ),
        case(
            "hdr10+ falls back to hdr10 when the device lacks hdr10+",
            vec![file(
                1,
                "mkv",
                video("hevc", 3840, 2160, 10, &["hdr10", "hdr10plus"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("webos"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hdr10")),
                ..Default::default()
            },
        ),
        case(
            "hdr10+ is kept on tizen",
            vec![file(
                1,
                "mkv",
                video("hevc", 3840, 2160, 10, &["hdr10", "hdr10plus"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hdr10plus")),
                ..Default::default()
            },
        ),
        case(
            "hlg plays as hlg",
            vec![file(
                1,
                "mkv",
                video("hevc", 3840, 2160, 10, &["hlg"]),
                vec![audio(1, "aac", 2, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hlg")),
                ..Default::default()
            },
        ),
        case(
            "dv profile 8.1 plays as dv on lg",
            vec![file(
                1,
                "mkv",
                dv(8, 1, &["dv", "hdr10"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("webos"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("dv")),
                ..Default::default()
            },
        ),
        case(
            "dv profile 8.1 falls back to hdr10 on tizen",
            vec![file(
                1,
                "mkv",
                dv(8, 1, &["dv", "hdr10"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hdr10")),
                ..Default::default()
            },
        ),
        case(
            "dv profile 7 falls back to the hdr10 base layer",
            vec![file(
                1,
                "mkv",
                dv(7, 6, &["dv", "hdr10"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hdr10")),
                ..Default::default()
            },
        ),
        case(
            "dv profile 8.4 falls back to hlg",
            vec![file(
                1,
                "mkv",
                dv(8, 4, &["dv", "hlg"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("hlg")),
                ..Default::default()
            },
        ),
        case(
            "dv profile 5 without dv support is unsupported",
            vec![file(
                1,
                "mp4",
                dv(5, 0, &["dv"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("hdr_format:dv"),
                ..Default::default()
            },
        ),
        case(
            "dv profile 5 plays on apple tv",
            vec![file(
                1,
                "mp4",
                dv(5, 0, &["dv"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tvos"),
            req(),
            Expect {
                method: Some(Direct),
                hdr: Some(Some("dv")),
                ..Default::default()
            },
        ),
        // --- audio ---
        case(
            "dts on tizen is transcoded to eac3 5.1",
            vec![hevc_hdr10_mkv(vec![audio(1, "dts", 8, "eng")])],
            profile("tizen"),
            req(),
            Expect {
                method: Some(AudioTranscode),
                audio_mode: Some(Transcode),
                audio_codec: Some("eac3"),
                audio_channels: Some(6),
                reason: Some("audio_codec_unsupported:dts"),
                playable: Some((1, Playable::Transcode)),
                ..Default::default()
            },
        ),
        case(
            "transcode picks ac3 when the device has no eac3",
            vec![hevc_hdr10_mkv(vec![audio(1, "truehd", 8, "eng")])],
            {
                let mut p = profile("tizen");
                p.audio.retain(|a| a.codec != "eac3");
                p
            },
            req(),
            Expect {
                audio_codec: Some("ac3"),
                audio_channels: Some(6),
                ..Default::default()
            },
        ),
        case(
            "stereo source is transcoded to aac stereo",
            vec![h264_mkv(vec![audio(1, "flac", 2, "eng")])],
            profile("tizen"),
            req(),
            Expect {
                method: Some(AudioTranscode),
                audio_codec: Some("aac"),
                audio_channels: Some(2),
                ..Default::default()
            },
        ),
        case(
            "surround falls back to aac stereo when the device has no ac3/eac3",
            vec![h264_mkv(vec![audio(1, "dts", 6, "eng")])],
            only_aac(profile("tizen")),
            req(),
            Expect {
                method: Some(AudioTranscode),
                audio_codec: Some("aac"),
                audio_channels: Some(2),
                ..Default::default()
            },
        ),
        case(
            "generated sidecar is preferred over transcoding",
            vec![generated(
                hevc_hdr10_mkv(vec![audio(1, "dts", 6, "eng")]),
                1,
            )],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Remux),
                audio_mode: Some(Generated),
                audio_codec: Some("eac3"),
                playable: Some((1, Playable::Generated)),
                ..Default::default()
            },
        ),
        case(
            "supported track of the same language replaces an unsupported one",
            vec![hevc_hdr10_mkv(vec![
                default(audio(1, "dts", 6, "cze")),
                audio(2, "ac3", 6, "cze"),
            ])],
            profile("tizen"),
            req(),
            Expect {
                method: Some(Direct),
                audio_stream: Some(2),
                audio_mode: Some(Copy),
                ..Default::default()
            },
        ),
        case(
            "a different language is never used as a replacement",
            vec![hevc_hdr10_mkv(vec![
                default(audio(1, "dts", 6, "cze")),
                audio(2, "ac3", 6, "eng"),
            ])],
            profile("tizen"),
            req(),
            Expect {
                method: Some(AudioTranscode),
                audio_stream: Some(1),
                ..Default::default()
            },
        ),
        case(
            "preferred language wins over the default flag",
            vec![hevc_hdr10_mkv(vec![
                default(audio(1, "eac3", 6, "eng")),
                audio(2, "ac3", 6, "cze"),
            ])],
            profile("tizen"),
            langs(&["cze", "eng"]),
            Expect {
                audio_stream: Some(2),
                ..Default::default()
            },
        ),
        case(
            "second preferred language is used when the first is missing",
            vec![hevc_hdr10_mkv(vec![
                default(audio(1, "eac3", 6, "ger")),
                audio(2, "ac3", 6, "eng"),
            ])],
            profile("tizen"),
            langs(&["cze", "eng"]),
            Expect {
                audio_stream: Some(2),
                ..Default::default()
            },
        ),
        case(
            "default flag is used without a language match",
            vec![hevc_hdr10_mkv(vec![
                audio(1, "eac3", 6, "eng"),
                default(audio(2, "ac3", 6, "ger")),
            ])],
            profile("tizen"),
            langs(&["cze"]),
            Expect {
                audio_stream: Some(2),
                ..Default::default()
            },
        ),
        case(
            "commentary is not picked automatically",
            vec![hevc_hdr10_mkv(vec![
                commentary(audio(1, "aac", 2, "eng")),
                audio(2, "eac3", 6, "eng"),
            ])],
            profile("tizen"),
            langs(&["eng"]),
            Expect {
                audio_stream: Some(2),
                ..Default::default()
            },
        ),
        case(
            "explicitly requested stream is honoured",
            vec![hevc_hdr10_mkv(vec![
                default(audio(1, "eac3", 6, "eng")),
                audio(2, "ac3", 6, "cze"),
            ])],
            profile("tizen"),
            audio_req(2),
            Expect {
                method: Some(Direct),
                audio_stream: Some(2),
                ..Default::default()
            },
        ),
        case(
            "too many channels for the codec cap triggers transcoding",
            vec![h264_mkv(vec![audio(1, "aac", 8, "eng")])],
            profile("tizen"),
            req(),
            Expect {
                method: Some(AudioTranscode),
                audio_codec: Some("eac3"),
                audio_channels: Some(6),
                ..Default::default()
            },
        ),
        case(
            "unsupported audio without hls is unsupported",
            vec![h264_mkv(vec![audio(1, "dts", 6, "eng")])],
            no_hls(profile("tizen")),
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("audio_codec:dts"),
                playable: Some((1, Playable::No)),
                ..Default::default()
            },
        ),
        // --- container and delivery ---
        case(
            "mkv on apple is remuxed to hls",
            vec![file(
                1,
                "mkv",
                video("hevc", 3840, 2160, 10, &["hdr10"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("tvos"),
            req(),
            Expect {
                method: Some(Remux),
                audio_mode: Some(Copy),
                reason: Some("container:mkv"),
                ..Default::default()
            },
        ),
        case(
            "mp4 on apple plays direct",
            vec![file(
                1,
                "mp4",
                video("hevc", 3840, 2160, 10, &["hdr10"]),
                vec![audio(1, "eac3", 6, "eng")],
            )],
            profile("ios"),
            req(),
            Expect {
                method: Some(Direct),
                ..Default::default()
            },
        ),
        case(
            "unsupported container without hls is unsupported",
            vec![file(
                1,
                "avi",
                video("h264", 1920, 1080, 8, &[]),
                vec![audio(1, "aac", 2, "eng")],
            )],
            no_hls(profile("tizen")),
            req(),
            Expect {
                method: Some(Unsupported),
                reason: Some("container:avi"),
                ..Default::default()
            },
        ),
        case(
            "source without range support goes through hls",
            vec![not_seekable(h264_mkv(vec![audio(1, "aac", 2, "eng")]))],
            profile("linux"),
            req(),
            Expect {
                method: Some(Remux),
                reason: Some("source_not_seekable"),
                ..Default::default()
            },
        ),
        case(
            "hls-only device remuxes even a compatible file",
            vec![h264_mkv(vec![audio(1, "aac", 2, "eng")])],
            no_direct(profile("linux")),
            req(),
            Expect {
                method: Some(Remux),
                ..Default::default()
            },
        ),
        case(
            "bitrate over the limit is reported but still plays",
            vec![h264_mkv(vec![audio(1, "aac", 2, "eng")])],
            {
                let mut p = profile("linux");
                p.max_bitrate = Some(10_000_000);
                p
            },
            req(),
            Expect {
                method: Some(Direct),
                reason: Some("bitrate_exceeds_limit:20000000"),
                ..Default::default()
            },
        ),
        // --- version selection ---
        case(
            "direct version beats a higher resolution that needs transcoding",
            vec![
                file(
                    1,
                    "mkv",
                    video("hevc", 3840, 2160, 10, &["hdr10"]),
                    vec![audio(1, "dts", 6, "eng")],
                ),
                file(
                    2,
                    "mkv",
                    video("h264", 1920, 1080, 8, &[]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
            ],
            profile("tizen"),
            req(),
            Expect {
                file: Some(2),
                method: Some(Direct),
                ..Default::default()
            },
        ),
        case(
            "higher resolution wins among direct versions",
            vec![
                file(
                    1,
                    "mkv",
                    video("h264", 1920, 1080, 8, &[]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
                file(
                    2,
                    "mkv",
                    video("hevc", 3840, 2160, 10, &[]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
            ],
            profile("tizen"),
            req(),
            Expect {
                file: Some(2),
                ..Default::default()
            },
        ),
        case(
            "hdr wins at equal resolution",
            vec![
                file(
                    1,
                    "mkv",
                    video("hevc", 3840, 2160, 10, &[]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
                file(
                    2,
                    "mkv",
                    video("hevc", 3840, 2160, 10, &["hdr10"]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
            ],
            profile("tizen"),
            req(),
            Expect {
                file: Some(2),
                hdr: Some(Some("hdr10")),
                ..Default::default()
            },
        ),
        case(
            "unplayable 4k loses to a playable 1080p",
            vec![
                file(
                    1,
                    "mkv",
                    dv(5, 0, &["dv"]),
                    vec![audio(1, "eac3", 6, "eng")],
                ),
                file(
                    2,
                    "mkv",
                    video("h264", 1920, 1080, 8, &[]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
            ],
            profile("tizen"),
            req(),
            Expect {
                file: Some(2),
                method: Some(Direct),
                ..Default::default()
            },
        ),
        case(
            "explicit file id is used even if worse",
            vec![
                file(
                    1,
                    "mkv",
                    video("h264", 1920, 1080, 8, &[]),
                    vec![audio(1, "ac3", 6, "eng")],
                ),
                file(
                    2,
                    "mkv",
                    video("hevc", 3840, 2160, 10, &[]),
                    vec![audio(1, "dts", 6, "eng")],
                ),
            ],
            profile("tizen"),
            PlanRequest {
                file_id: Some(id(2)),
                ..req()
            },
            Expect {
                file: Some(2),
                method: Some(AudioTranscode),
                ..Default::default()
            },
        ),
        // --- subtitles ---
        case(
            "embedded srt is read from the file in direct play",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![sub(2, "subrip", "cze")],
            )],
            profile("linux"),
            req(),
            Expect {
                subtitle: Some((0, true, Emb, "srt")),
                ..Default::default()
            },
        ),
        case(
            "embedded srt is served as webvtt when the client cannot read embedded tracks",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![sub(2, "subrip", "cze")],
            )],
            profile("tizen"),
            req(),
            Expect {
                subtitle: Some((0, true, Ext, "webvtt")),
                ..Default::default()
            },
        ),
        case(
            "embedded subtitles are external during hls",
            vec![with_subs(
                h264_mkv(vec![audio(1, "dts", 6, "eng")]),
                vec![sub(2, "ass", "cze")],
            )],
            only_aac(profile("android")),
            req(),
            Expect {
                method: Some(AudioTranscode),
                subtitle: Some((0, true, Ext, "ass")),
                ..Default::default()
            },
        ),
        case(
            "ass falls back to webvtt for clients without ass",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![ext_sub(50, "ass", "cze")],
            )],
            profile("tizen"),
            req(),
            Expect {
                subtitle: Some((0, true, Ext, "webvtt")),
                ..Default::default()
            },
        ),
        case(
            "pgs is available in direct play on a capable client",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![sub(2, "hdmv_pgs_subtitle", "cze")],
            )],
            profile("web"),
            req(),
            Expect {
                subtitle: Some((0, true, Emb, "pgs")),
                ..Default::default()
            },
        ),
        case(
            "pgs is never burned in on a tv",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![sub(2, "hdmv_pgs_subtitle", "cze")],
            )],
            profile("tizen"),
            req(),
            Expect {
                subtitle: Some((0, false, Emb, "pgs")),
                ..Default::default()
            },
        ),
        case(
            "pgs is unavailable during hls",
            vec![with_subs(
                h264_mkv(vec![audio(1, "dts", 6, "eng")]),
                vec![sub(2, "hdmv_pgs_subtitle", "cze")],
            )],
            only_aac(profile("android")),
            req(),
            Expect {
                method: Some(AudioTranscode),
                subtitle: Some((0, false, Emb, "pgs")),
                ..Default::default()
            },
        ),
        case(
            "forced subtitles in the audio language are selected automatically",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "cze")]),
                vec![sub(2, "subrip", "cze"), forced(sub(3, "subrip", "cze"))],
            )],
            profile("tizen"),
            req(),
            Expect {
                selected_subtitle: Some(Some(1)),
                ..Default::default()
            },
        ),
        case(
            "subtitles off overrides forced",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "cze")]),
                vec![forced(sub(3, "subrip", "cze"))],
            )],
            profile("tizen"),
            sub_req(SubtitleChoice::Off),
            Expect {
                selected_subtitle: Some(None),
                ..Default::default()
            },
        ),
        case(
            "explicit subtitle choice is selected",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![sub(2, "subrip", "eng"), ext_sub(50, "subrip", "cze")],
            )],
            profile("tizen"),
            sub_req(SubtitleChoice::Track(SubtitleRef::External(id(50)))),
            Expect {
                selected_subtitle: Some(Some(1)),
                ..Default::default()
            },
        ),
        case(
            "unavailable subtitle choice is not selected",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![sub(2, "hdmv_pgs_subtitle", "cze")],
            )],
            profile("tizen"),
            sub_req(SubtitleChoice::Track(SubtitleRef::Embedded(2))),
            Expect {
                selected_subtitle: Some(None),
                ..Default::default()
            },
        ),
        case(
            "preferred subtitle language of the series is selected",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![
                    sub(2, "subrip", "eng"),
                    forced(sub(3, "subrip", "cze")),
                    sub(4, "subrip", "cze"),
                ],
            )],
            profile("tizen"),
            PlanRequest {
                subtitle_languages: vec!["cze".into()],
                ..req()
            },
            Expect {
                selected_subtitle: Some(Some(2)),
                ..Default::default()
            },
        ),
        case(
            "missing preferred subtitle language falls back to forced",
            vec![with_subs(
                h264_mkv(vec![audio(1, "aac", 2, "eng")]),
                vec![forced(sub(3, "subrip", "eng"))],
            )],
            profile("tizen"),
            PlanRequest {
                subtitle_languages: vec!["cze".into()],
                ..req()
            },
            Expect {
                selected_subtitle: Some(Some(0)),
                ..Default::default()
            },
        ),
    ]
}

#[test]
fn decision_table() {
    let cases = cases();
    assert!(cases.len() >= 30, "S5 requires at least 30 scenarios");
    for c in &cases {
        check(c);
    }
}

#[test]
fn transcode_policy_order_is_respected() {
    let f = vec![h264_mkv(vec![audio(1, "dts", 6, "eng")])];
    let policy = TranscodePolicy {
        codecs: vec!["ac3".into(), "eac3".into(), "aac".into()],
        ..TranscodePolicy::default()
    };
    let p = plan(&f, &profile("tizen"), &req(), &policy).unwrap();
    assert_eq!(p.audio.unwrap().output_codec, "ac3");
}

#[test]
fn unknown_file_id_yields_no_plan() {
    let f = vec![h264_mkv(vec![])];
    let r = PlanRequest {
        file_id: Some(id(42)),
        ..req()
    };
    assert!(plan(&f, &profile("web"), &r, &TranscodePolicy::default()).is_none());
    assert!(plan(&[], &profile("web"), &req(), &TranscodePolicy::default()).is_none());
}

// --- user default subtitles (mode and languages) ---

mod subtitle_rule {
    use super::*;

    fn langs(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| (*s).to_owned()).collect()
    }

    /// A file with audio `audio_lang`, full Czech and English subtitles and forced subtitles in the audio language.
    fn selected(audio_lang: &str, preferred: &[&str], mode: SubtitleMode) -> Option<String> {
        let file = FileCandidate {
            subtitles: vec![
                sub(5, "subrip", "cze"),
                sub(6, "subrip", "eng"),
                forced(sub(7, "subrip", audio_lang)),
            ],
            ..file(
                1,
                "mkv",
                video("h264", 1920, 1080, 8, &[]),
                vec![audio(1, "aac", 2, audio_lang)],
            )
        };
        let request = PlanRequest {
            subtitle_languages: langs(preferred),
            subtitle_rule: SubtitleRule {
                mode,
                languages: langs(&["cze", "eng"]),
                understood: langs(&["cze", "slo"]),
            },
            ..req()
        };
        let plan = plan(
            &[file],
            &profile("web"),
            &request,
            &TranscodePolicy::default(),
        )
        .unwrap();
        plan.subtitles.iter().find(|s| s.selected).map(|s| {
            format!(
                "{}{}",
                s.language.clone().unwrap_or_default(),
                if s.is_forced { "-forced" } else { "" }
            )
        })
    }

    #[test]
    fn modes() {
        use SubtitleMode::*;
        // forced only (default): full subtitles never on their own
        assert_eq!(selected("eng", &[], Forced).as_deref(), Some("eng-forced"));
        // off: not even forced
        assert_eq!(selected("eng", &[], Off), None);
        // always: full in the first preferred language
        assert_eq!(selected("cze", &[], Always).as_deref(), Some("cze"));
        // foreign audio: English audio → Czech subtitles, Czech audio → forced only
        assert_eq!(selected("eng", &[], Foreign).as_deref(), Some("cze"));
        assert_eq!(selected("cze", &[], Foreign).as_deref(), Some("cze-forced"));
    }

    #[test]
    fn title_choice_beats_user_setting() {
        use SubtitleMode::*;
        // a series with English subtitles chosen applies even in the "off" mode
        assert_eq!(selected("eng", &["eng"], Off).as_deref(), Some("eng"));
        assert_eq!(selected("cze", &["eng"], Foreign).as_deref(), Some("eng"));
    }
}
