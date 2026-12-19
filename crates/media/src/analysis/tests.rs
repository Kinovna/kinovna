//! Tests of normalization, track pairing, summary and badges over stored ffprobe and MediaInfo outputs.

use serde_json::Value;

use super::summary::{badges, summarize};
use super::*;

fn fixture(name: &str) -> (Value, Value, String) {
    let path = format!(
        "{}/tests/fixtures/analysis/{name}.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    (
        raw["ffprobe"].clone(),
        raw["mediainfo"].clone(),
        raw["file_name"].as_str().unwrap().to_owned(),
    )
}

fn analyze_fixture(name: &str, with_mediainfo: bool) -> Analysis {
    let (ff, mi, file) = fixture(name);
    analyze(&ff, with_mediainfo.then_some(&mi), Some(&file)).unwrap()
}

fn stream(a: &Analysis, index: i32) -> &StreamInfo {
    a.streams.iter().find(|s| s.stream_index == index).unwrap()
}

#[test]
fn uhd_remux_with_dolby_vision_profile_7_fel() {
    let a = analyze_fixture("uhd_remux_dv_p7_fel", true);
    assert_eq!(a.container.as_deref(), Some("mkv"));
    assert_eq!(a.duration_ms, Some(9_331_152));
    assert_eq!(a.chapters_count, 2);
    assert!(a.warnings.is_empty(), "{:?}", a.warnings);

    let v = stream(&a, 0);
    assert_eq!(v.kind, Some(StreamKind::Video));
    assert_eq!(
        (v.width, v.height, v.bit_depth),
        (Some(3840), Some(2160), Some(10))
    );
    assert_eq!(v.hdr_formats, [HdrFormat::Hdr10, HdrFormat::Dv]);
    assert_eq!(
        (v.dv_profile, v.dv_level, v.dv_bl_compat, v.dv_has_el),
        (Some(7), Some(6), Some(6), Some(true))
    );
    assert_eq!(v.max_cll, Some(1214));
    assert_eq!(v.max_fall, Some(331));
    assert_eq!(
        v.mastering_display.as_deref(),
        Some("Display P3, min: 0.0001 cd/m2, max: 1000 cd/m2")
    );
    assert_eq!(v.frame_rate, Some(23.976));
    assert_eq!(v.chroma.as_deref(), Some("4:2:0"));
    assert_eq!(v.scan_type.as_deref(), Some("progressive"));
    assert_eq!(v.level.as_deref(), Some("5.1"));

    let truehd = stream(&a, 1);
    assert_eq!(truehd.spatial, Spatial::Atmos);
    assert_eq!(truehd.is_lossless, Some(true));
    assert_eq!(
        truehd.codec_commercial.as_deref(),
        Some("Dolby TrueHD with Dolby Atmos")
    );
    assert_eq!(truehd.bitrate, Some(4_523_000));
    assert_eq!(truehd.language.as_deref(), Some("eng"));

    let dts = stream(&a, 2);
    assert_eq!(dts.spatial, Spatial::None);
    assert_eq!(dts.is_lossless, Some(true));
    assert_eq!(dts.profile.as_deref(), Some("MA / Core"));
    assert_eq!(dts.language.as_deref(), Some("cze"));

    let commentary = stream(&a, 3);
    assert!(commentary.is_commentary);
    assert_eq!(commentary.is_lossless, Some(false));

    let pgs = stream(&a, 4);
    assert_eq!((pgs.is_text, pgs.element_count), (Some(false), Some(3104)));
    // 84 subtitles against 3104 in the same language → forced suggestion
    assert_eq!(a.suggested_forced, [5]);
    let forced = stream(&a, 6);
    assert!(forced.is_forced && forced.is_default);
    let sdh = stream(&a, 7);
    assert!(sdh.is_sdh);
    assert_eq!(sdh.is_text, Some(true));
    assert_eq!(stream(&a, 8).kind, Some(StreamKind::Attachment));

    let summary = summarize(&a.streams, a.chapters_count);
    assert_eq!(summary.resolution_class.as_deref(), Some("2160p"));
    assert_eq!(summary.best_audio.as_deref(), Some("TrueHD Atmos 7.1"));
    assert!(summary.has_atmos && summary.has_lossless_audio && !summary.has_dtsx);
    assert_eq!(summary.audio_languages, ["eng", "cze"]);
    assert_eq!(summary.subtitle_languages, ["eng", "cze"]);
    assert_eq!(
        badges(&summary),
        [
            "4K",
            "DV P7",
            "TrueHD Atmos 7.1",
            "CZ · EN audio",
            "CZ · EN subtitles"
        ]
    );
}

#[test]
fn webdl_with_dv_profile_8_and_hdr10plus() {
    let a = analyze_fixture("webdl_dv_p8_hdr10plus", true);
    let v = stream(&a, 0);
    assert_eq!(
        v.hdr_formats,
        [HdrFormat::Hdr10, HdrFormat::Hdr10plus, HdrFormat::Dv]
    );
    assert_eq!(
        (v.dv_profile, v.dv_bl_compat, v.dv_has_el),
        (Some(8), Some(1), Some(false))
    );
    assert_eq!(v.frame_rate, Some(24.0));

    let joc = stream(&a, 1);
    assert_eq!(joc.spatial, Spatial::Atmos);
    assert_eq!(joc.is_lossless, Some(false));
    assert_eq!(stream(&a, 2).spatial, Spatial::None);
    assert_eq!(stream(&a, 2).language.as_deref(), Some("cze"), "cs → cze");
    assert_eq!(stream(&a, 3).language.as_deref(), Some("cze"), "ces → cze");
    assert!(stream(&a, 4).is_sdh);
    assert!(a.suggested_forced.is_empty());

    let summary = summarize(&a.streams, a.chapters_count);
    // width 3840 at height 1606 (2.39:1) is still 4K
    assert_eq!(
        badges(&summary),
        [
            "4K",
            "DV P8",
            "HDR10+",
            "EAC3 Atmos 5.1",
            "CZ · EN audio",
            "CZ · EN subtitles"
        ]
    );
}

#[test]
fn bluray_ts_with_dtsx_pairs_by_type_order() {
    let a = analyze_fixture("bluray_dtsx_ts", true);
    assert_eq!(a.container.as_deref(), Some("m2ts"));
    // a data track is ignored
    assert_eq!(a.streams.len(), 4);
    // StreamOrder "0-1" does not match the index, pairing goes by order within the type
    let x = stream(&a, 1);
    assert_eq!(x.spatial, Spatial::Dtsx);
    assert_eq!(x.is_lossless, Some(true));
    assert_eq!(x.bitrate, Some(5_600_000));
    let hra = stream(&a, 2);
    assert_eq!(hra.spatial, Spatial::None);
    assert_eq!(hra.is_lossless, Some(false));
    assert_eq!(hra.language.as_deref(), Some("slo"));
    assert_eq!(stream(&a, 0).level.as_deref(), Some("4.1"));

    let summary = summarize(&a.streams, a.chapters_count);
    assert!(summary.has_dtsx);
    assert_eq!(summary.best_audio.as_deref(), Some("DTS:X 7.1"));
    assert_eq!(summary::audio_format_name(hra), "DTS-HD HRA 5.1");
    assert_eq!(
        badges(&summary),
        ["1080p", "DTS:X 7.1", "SK · EN audio", "CZ subtitles"]
    );
}

#[test]
fn works_without_mediainfo() {
    let a = analyze_fixture("uhd_remux_dv_p7_fel", false);
    assert_eq!(a.warnings, ["mediainfo_unavailable"]);
    let v = stream(&a, 0);
    // DV details from ffprobe, HDR10 from the transfer function
    assert_eq!(v.hdr_formats, [HdrFormat::Hdr10, HdrFormat::Dv]);
    assert_eq!(v.dv_profile, Some(7));
    // without MediaInfo, Atmos in TrueHD cannot be detected, but DTS-HD MA can (ffprobe profile)
    assert_eq!(stream(&a, 1).spatial, Spatial::None);
    assert_eq!(stream(&a, 2).is_lossless, Some(true));
    assert_eq!(stream(&a, 1).bitrate, Some(4_523_000), "BPS tag");
    assert_eq!(
        stream(&a, 4).element_count,
        Some(3104),
        "NUMBER_OF_FRAMES tag"
    );
}

#[test]
fn mismatched_mediainfo_is_reported() {
    let (ff, mut mi, file) = fixture("webdl_dv_p8_hdr10plus");
    // MediaInfo does not see one subtitle track
    mi["media"]["track"].as_array_mut().unwrap().pop();
    let a = analyze(&ff, Some(&mi), Some(&file)).unwrap();
    assert!(a.warnings.contains(&"mediainfo_mismatch".to_owned()));
    assert_eq!(stream(&a, 3).element_count, Some(812));
}

#[test]
fn empty_probe_is_error() {
    let ff = serde_json::json!({ "streams": [], "format": {} });
    assert_eq!(analyze(&ff, None, None), Err(AnalysisError::NoStreams));
}
