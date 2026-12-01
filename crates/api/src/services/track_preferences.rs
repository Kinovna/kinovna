//! A user's (profile) default audio and subtitle languages. They apply on all clients: the server
//! picks tracks in the playback plan. A choice for a specific title (series) takes precedence.

use kinovna_domain::lang::iso639_2;
use kinovna_domain::playback::{SubtitleMode, SubtitleRule};
use kinovna_media::analysis::lang;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::i18n;
use crate::state::AppState;

const KEY: &str = "playback.tracks";
/// Max. number of languages in one list.
const MAX_LANGUAGES: usize = 8;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TrackPreferences {
    /// Audio languages in order (ISO 639-2, e.g. `cze`, `eng`); empty = the interface language.
    #[serde(default)]
    pub audio_languages: Vec<String>,
    /// Subtitle languages in order; empty = the interface language.
    #[serde(default)]
    pub subtitle_languages: Vec<String>,
    /// When to turn subtitles on automatically.
    #[serde(default)]
    pub subtitle_mode: SubtitleMode,
}

/// Language codes unified to ISO 639-2 (`cs` → `cze`), without duplicates.
fn normalized(field: &str, codes: &[String]) -> AppResult<Vec<String>> {
    if codes.len() > MAX_LANGUAGES {
        return Err(AppError::field(field, "too many languages"));
    }
    let mut out: Vec<String> = Vec::new();
    for code in codes {
        let code = lang::normalize(code.trim())
            .ok_or_else(|| AppError::field(field, format!("unknown language {code}")))?;
        if !out.contains(&code) {
            out.push(code);
        }
    }
    Ok(out)
}

pub async fn get(state: &AppState, user_id: Uuid) -> AppResult<TrackPreferences> {
    Ok(kinovna_db::user_settings::get(state.db(), user_id, KEY)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

pub async fn save(
    state: &AppState,
    user_id: Uuid,
    prefs: TrackPreferences,
) -> AppResult<TrackPreferences> {
    let prefs = TrackPreferences {
        audio_languages: normalized("audio_languages", &prefs.audio_languages)?,
        subtitle_languages: normalized("subtitle_languages", &prefs.subtitle_languages)?,
        subtitle_mode: prefs.subtitle_mode,
    };
    if prefs == TrackPreferences::default() {
        kinovna_db::user_settings::delete(state.db(), user_id, KEY).await?;
    } else {
        let value = serde_json::to_value(&prefs).expect("preferences serialize");
        kinovna_db::user_settings::upsert(
            state.db(),
            user_id,
            KEY,
            &value,
            time::OffsetDateTime::now_utc(),
        )
        .await?;
    }
    Ok(prefs)
}

/// Audio languages and the subtitle rule for the playback plan (empty lists = the interface language).
pub async fn resolved(state: &AppState, user_id: Uuid) -> AppResult<(Vec<String>, SubtitleRule)> {
    let prefs = get(state, user_id).await?;
    let ui = i18n::user_language(state, user_id).await?;
    let ui: Vec<String> = iso639_2(&ui).map(str::to_owned).into_iter().collect();
    let or_ui = |list: Vec<String>| if list.is_empty() { ui.clone() } else { list };
    let audio = or_ui(prefs.audio_languages);
    let rule = SubtitleRule {
        mode: prefs.subtitle_mode,
        languages: or_ui(prefs.subtitle_languages),
        understood: audio.clone(),
    };
    Ok((audio, rule))
}

// ---------- subtitle appearance ----------

const STYLE_KEY: &str = "playback.subtitle_style";

/// Subtitle text outline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleEdge {
    #[default]
    Outline,
    Shadow,
    /// Dark background behind the text.
    Box,
    None,
}

/// Appearance of a user's text subtitles (SRT, WebVTT); each client converts it to its
/// default size. ASS subtitles keep their own styles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SubtitleStyle {
    /// Multiple of the default size (0.5–3).
    #[serde(default = "default_scale")]
    pub scale: f32,
    /// Font color `#rrggbb`.
    #[serde(default = "default_color")]
    pub color: String,
    #[serde(default)]
    pub edge: SubtitleEdge,
    /// Vertical position as a percentage of the image height (100 = bottom, 50 = middle).
    #[serde(default = "default_position")]
    pub position: u8,
    #[serde(default)]
    pub bold: bool,
}

fn default_scale() -> f32 {
    1.0
}
fn default_color() -> String {
    "#ffffff".into()
}
fn default_position() -> u8 {
    100
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            scale: default_scale(),
            color: default_color(),
            edge: SubtitleEdge::default(),
            position: default_position(),
            bold: false,
        }
    }
}

impl SubtitleStyle {
    fn validate(&self) -> AppResult<()> {
        if !(0.5..=3.0).contains(&self.scale) {
            return Err(AppError::field("scale", "must be between 0.5 and 3"));
        }
        let hex = self.color.strip_prefix('#').unwrap_or("");
        if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(AppError::field("color", "must be #rrggbb"));
        }
        if !(50..=100).contains(&self.position) {
            return Err(AppError::field("position", "must be between 50 and 100"));
        }
        Ok(())
    }
}

pub async fn style(state: &AppState, user_id: Uuid) -> AppResult<SubtitleStyle> {
    Ok(
        kinovna_db::user_settings::get(state.db(), user_id, STYLE_KEY)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default(),
    )
}

pub async fn save_style(
    state: &AppState,
    user_id: Uuid,
    mut style: SubtitleStyle,
) -> AppResult<SubtitleStyle> {
    style.validate()?;
    style.color = style.color.to_ascii_lowercase();
    // to tenths (no noise from the slider)
    style.scale = (style.scale * 100.0).round() / 100.0;
    if style == SubtitleStyle::default() {
        kinovna_db::user_settings::delete(state.db(), user_id, STYLE_KEY).await?;
    } else {
        let value = serde_json::to_value(&style).expect("style serializes");
        kinovna_db::user_settings::upsert(
            state.db(),
            user_id,
            STYLE_KEY,
            &value,
            time::OffsetDateTime::now_utc(),
        )
        .await?;
    }
    Ok(style)
}
