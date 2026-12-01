//! Device capability profile (server specification 5.9) and default profiles per platform.
//!
//! Order in which a device profile is looked up: the profile stored on the device (client or admin) →
//! the overridden platform default profile in settings (`devices.default_profiles`) → the built-in profile
//! from `profiles/*.json`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// Client platforms (values of `devices.platform`).
pub const PLATFORMS: &[&str] = &[
    "web",
    "windows",
    "macos",
    "linux",
    "webos",
    "tizen",
    "tvos",
    "ios",
    "androidtv",
    "android",
];

const BUILTIN: &[(&str, &str)] = &[
    ("web", include_str!("../profiles/web.json")),
    ("windows", include_str!("../profiles/desktop.json")),
    ("macos", include_str!("../profiles/desktop.json")),
    ("linux", include_str!("../profiles/desktop.json")),
    ("webos", include_str!("../profiles/webos.json")),
    ("tizen", include_str!("../profiles/tizen.json")),
    ("tvos", include_str!("../profiles/apple.json")),
    ("ios", include_str!("../profiles/apple.json")),
    ("androidtv", include_str!("../profiles/android.json")),
    ("android", include_str!("../profiles/android.json")),
];

/// HDR formats the decision engine understands.
pub const HDR_FORMATS: &[&str] = &["hdr10", "hdr10plus", "hlg", "dv"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CapabilityProfile {
    /// Player implementation (`movi`, `mpv`, `avplay`, `webos-video`, `avplayer`, `exoplayer`).
    pub player: String,
    pub delivery: DeliveryCaps,
    /// Containers for direct play (`mkv`, `mp4`, `webm`, `ts`, ...).
    pub containers: Vec<String>,
    pub video: Vec<VideoCaps>,
    pub audio: Vec<AudioCaps>,
    /// Codecs the player sends to the receiver without decoding.
    #[serde(default)]
    pub audio_passthrough: Vec<String>,
    pub subtitles: SubtitleCaps,
    /// Max. bitrate in b/s (`null` = no limit).
    #[serde(default)]
    pub max_bitrate: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryCaps {
    pub direct: bool,
    pub hls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct VideoCaps {
    /// Codec name per ffprobe (`hevc`, `h264`, `av1`, `vp9`, ...).
    pub codec: String,
    pub max_width: i32,
    pub max_height: i32,
    pub max_bit_depth: i32,
    /// `hdr10`, `hdr10plus`, `hlg`.
    #[serde(default)]
    pub hdr: Vec<String>,
    /// Dolby Vision profiles the device supports natively.
    #[serde(default)]
    pub dv_profiles: Vec<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AudioCaps {
    /// Codec name per ffprobe (`aac`, `ac3`, `eac3`, `dts`, `truehd`, `flac`, `opus`, ...).
    pub codec: String,
    pub max_channels: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SubtitleCaps {
    /// Text formats the client renders from an external file (`webvtt`, `srt`, `ass`).
    pub render_text: Vec<String>,
    /// Image formats (`pgs`, `dvb`, `vobsub`), only for direct play.
    pub render_image: Vec<String>,
    /// The client can read subtitles directly from the file during direct play.
    pub embedded: bool,
}

impl CapabilityProfile {
    pub fn from_value(value: &Value) -> Result<Self, String> {
        let profile: Self = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        profile.validate()?;
        Ok(profile)
    }

    /// Semantic check (serde verifies only the shape).
    pub fn validate(&self) -> Result<(), String> {
        if self.player.trim().is_empty() || self.player.len() > 32 {
            return Err("player must be 1–32 characters".into());
        }
        if !self.delivery.direct && !self.delivery.hls {
            return Err("at least one delivery method (direct or hls) must be enabled".into());
        }
        for (i, v) in self.video.iter().enumerate() {
            if v.codec.is_empty() || v.max_width <= 0 || v.max_height <= 0 || v.max_bit_depth <= 0 {
                return Err(format!(
                    "video[{i}]: codec and positive limits are required"
                ));
            }
            if let Some(h) = v
                .hdr
                .iter()
                .find(|h| !HDR_FORMATS.contains(&h.as_str()) || *h == "dv")
            {
                return Err(format!(
                    "video[{i}].hdr: unknown format '{h}' (use dv_profiles for Dolby Vision)"
                ));
            }
            if v.dv_profiles.iter().any(|p| !(0..=10).contains(p)) {
                return Err(format!("video[{i}].dv_profiles: profile must be 0–10"));
            }
        }
        for (i, a) in self.audio.iter().enumerate() {
            if a.codec.is_empty() || !(1..=32).contains(&a.max_channels) {
                return Err(format!(
                    "audio[{i}]: codec and max_channels 1–32 are required"
                ));
            }
        }
        if self.max_bitrate.is_some_and(|b| b <= 0) {
            return Err("max_bitrate must be positive or null".into());
        }
        Ok(())
    }
}

/// Built-in default platform profile.
pub fn builtin(platform: &str) -> Option<CapabilityProfile> {
    let (_, json) = BUILTIN.iter().find(|(p, _)| *p == platform)?;
    Some(serde_json::from_str(json).expect("builtin profile is valid"))
}

/// Default platform profile taking settings overrides into account (`devices.default_profiles`).
pub fn default_for(platform: &str, overrides: &Value) -> Option<CapabilityProfile> {
    overrides
        .get(platform)
        .and_then(|v| CapabilityProfile::from_value(v).ok())
        .or_else(|| builtin(platform))
}

/// Validator of the `devices.default_profiles` setting: `{ "<platform>": <profile>, ... }`.
pub fn validate_overrides(value: &Value) -> Result<(), String> {
    let Some(map) = value.as_object() else {
        return Err("must be a JSON object".into());
    };
    for (platform, profile) in map {
        if !PLATFORMS.contains(&platform.as_str()) {
            return Err(format!("unknown platform '{platform}'"));
        }
        CapabilityProfile::from_value(profile).map_err(|e| format!("{platform}: {e}"))?;
    }
    Ok(())
}

/// All built-in profiles (as a template for the settings UI).
pub fn builtins() -> BTreeMap<&'static str, CapabilityProfile> {
    PLATFORMS
        .iter()
        .filter_map(|p| builtin(p).map(|profile| (*p, profile)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn all_builtin_profiles_parse_and_validate() {
        for platform in PLATFORMS {
            let profile = builtin(platform).unwrap_or_else(|| panic!("missing {platform}"));
            profile
                .validate()
                .unwrap_or_else(|e| panic!("{platform}: {e}"));
        }
    }

    #[test]
    fn tizen_has_no_dts_or_truehd() {
        let tizen = builtin("tizen").unwrap();
        assert!(
            !tizen
                .audio
                .iter()
                .any(|a| a.codec == "dts" || a.codec == "truehd")
        );
    }

    #[test]
    fn overrides_replace_builtin_profile() {
        let mut custom = serde_json::to_value(builtin("webos").unwrap()).unwrap();
        custom["player"] = json!("custom");
        let overrides = json!({ "webos": custom });
        assert!(validate_overrides(&overrides).is_ok());
        assert_eq!(default_for("webos", &overrides).unwrap().player, "custom");
        assert_eq!(default_for("tizen", &overrides).unwrap().player, "avplay");
    }

    #[test]
    fn invalid_overrides_are_rejected() {
        assert!(validate_overrides(&json!({ "toaster": {} })).is_err());
        assert!(validate_overrides(&json!({ "web": { "player": "x" } })).is_err());
        let mut no_delivery = serde_json::to_value(builtin("web").unwrap()).unwrap();
        no_delivery["delivery"] = json!({ "direct": false, "hls": false });
        assert!(validate_overrides(&json!({ "web": no_delivery })).is_err());
        let mut dv_in_hdr = serde_json::to_value(builtin("web").unwrap()).unwrap();
        dv_in_hdr["video"][0]["hdr"] = json!(["dv"]);
        assert!(validate_overrides(&json!({ "web": dv_in_hdr })).is_err());
    }
}
