//! Watching (server specification 5.16): playback progress, watched, per-series track preferences
//! and the next episode. Every change is published as an event, so extensions can react
//! to it (`EventSink`, e.g. syncing watched state with another service).

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use kinovna_db::files::FileRow;
use kinovna_db::items::{self, ItemRow};
use kinovna_db::playback::{
    self as db_playback, PreferredVersion, Progress, StateRow, TrackPreference,
};
use kinovna_domain::settings::keys as setting_keys;
use kinovna_domain::watch::{ResumeRule, WatchedRule};
use kinovna_extensions::events::EventPayload;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// `PlaybackProgress` at most once a minute per user and item.
const PROGRESS_EVENT_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ProgressEvent {
    Start,
    Progress,
    Pause,
    /// Seek to a new position (reported immediately).
    Seek,
    Stop,
}

/// Client report (every 10 s, on pause, seek and stop).
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ProgressReport {
    pub media_item_id: Uuid,
    pub media_file_id: Option<Uuid>,
    pub position_ms: i64,
    /// Duration per the player (otherwise the file duration from the analysis).
    pub duration_ms: Option<i64>,
    /// Language of the audio being played (ISO 639-2). Saved as a series/movie preference.
    pub audio_language: Option<String>,
    /// Language of the displayed subtitles, `null` = subtitles off.
    pub subtitle_language: Option<String>,
    /// HLS session or another playback identifier (for events).
    pub session_id: Option<Uuid>,
    pub event: ProgressEvent,
}

/// Watch state of an item for the signed-in user.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct UserDataDto {
    pub position_ms: i64,
    pub duration_ms: Option<i64>,
    /// 0–1 (partly watched), `null` = not started or unknown duration.
    pub progress: Option<f32>,
    pub watched: bool,
    pub watch_count: i32,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_played_at: Option<OffsetDateTime>,
    /// Series and season: number of unwatched episodes with a file.
    pub unwatched_count: Option<i64>,
    /// There is something to cancel: the item is watched or partly watched, for a series and season at least one episode.
    pub started: bool,
    /// In the user's favorites.
    pub favorite: bool,
    /// In the "Want to watch" list.
    pub watchlist: bool,
    /// The user's custom lists the item is in.
    pub lists: Vec<Uuid>,
}

fn from_state(s: &StateRow) -> UserDataDto {
    let progress = s
        .duration_ms
        .filter(|d| *d > 0 && s.position_ms > 0 && !s.watched)
        .map(|d| (s.position_ms as f32 / d as f32).clamp(0.0, 1.0));
    UserDataDto {
        position_ms: s.position_ms,
        duration_ms: s.duration_ms,
        progress,
        watched: s.watched,
        started: s.watched || s.position_ms > 0,
        watch_count: s.watch_count,
        last_played_at: s.last_played_at,
        unwatched_count: None,
        ..Default::default()
    }
}

/// Rate limiting of `PlaybackProgress` events.
#[derive(Default)]
pub struct ProgressThrottle(Mutex<HashMap<(Uuid, Uuid), Instant>>);

impl ProgressThrottle {
    fn allow(&self, user_id: Uuid, item_id: Uuid) -> bool {
        let mut map = self.0.lock().expect("throttle lock");
        let now = Instant::now();
        match map.get(&(user_id, item_id)) {
            Some(last) if now.duration_since(*last) < PROGRESS_EVENT_INTERVAL => false,
            _ => {
                map.insert((user_id, item_id), now);
                true
            }
        }
    }
}

/// The series of an episode, or the item itself (track preferences apply to the whole series).
pub async fn preference_scope(state: &AppState, item: &ItemRow) -> AppResult<Uuid> {
    if item.kind != "episode" {
        return Ok(item.id);
    }
    let season = match item.parent_id {
        Some(id) => items::get(state.db(), id).await?,
        None => None,
    };
    Ok(season.and_then(|s| s.parent_id).unwrap_or(item.id))
}

/// Version key for remembering the choice: the label, otherwise the resolution class ("2160p"). This way
/// the choice for a series also applies to further episodes (their files have the same labels).
pub fn version_key(file: &FileRow) -> Option<&str> {
    file.label
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .or(file.summary.resolution_class.as_deref())
}

/// Version source outside the server storage (a web link, a plugin).
fn is_remote(file: &FileRow) -> bool {
    file.source_kind != "local"
}

/// Which of the versions matches the choice: exactly the chosen file (movie), otherwise the same label
/// and preferably the same source kind (further episodes of a series), otherwise the first with the same label.
fn matching_file(choice: &PreferredVersion, files: &[FileRow]) -> Option<Uuid> {
    if let Some(id) = choice
        .file_id
        .filter(|id| files.iter().any(|f| f.id == *id))
    {
        return Some(id);
    }
    let same_label = || {
        files
            .iter()
            .filter(|f| version_key(f).is_some_and(|k| k.eq_ignore_ascii_case(&choice.label)))
    };
    same_label()
        .find(|f| choice.remote.is_none_or(|remote| is_remote(f) == remote))
        .or_else(|| same_label().next())
        .map(|f| f.id)
}

/// Version of the item the user chose (for an episode by the choice for the series).
pub async fn preferred_file(
    state: &AppState,
    user_id: Uuid,
    item: &ItemRow,
    files: &[FileRow],
) -> AppResult<Option<Uuid>> {
    let scope = preference_scope(state, item).await?;
    Ok(db_playback::preferred_version(state.db(), user_id, scope)
        .await?
        .and_then(|choice| matching_file(&choice, files)))
}

/// Remembers the version for a series/movie (`None` = automatic selection by device).
pub async fn set_preferred_version(
    state: &AppState,
    user_id: Uuid,
    item: &ItemRow,
    file_id: Option<Uuid>,
) -> AppResult<()> {
    let file = match file_id {
        Some(id) => Some(
            kinovna_db::files::file(state.db(), id)
                .await?
                .filter(|f| f.media_item_id == item.id)
                .ok_or_else(|| {
                    AppError::field("media_file_id", "file does not belong to the item")
                })?,
        ),
        None => None,
    };
    let choice = match &file {
        Some(f) => Some(PreferredVersion {
            label: version_key(f)
                .ok_or_else(|| {
                    AppError::field("media_file_id", "version has no label or resolution")
                })?
                .to_owned(),
            file_id: Some(f.id),
            remote: Some(is_remote(f)),
        }),
        None => None,
    };
    let scope = preference_scope(state, item).await?;
    db_playback::save_preferred_version(
        state.db(),
        user_id,
        scope,
        choice.as_ref(),
        OffsetDateTime::now_utc(),
    )
    .await?;
    Ok(())
}

/// Track language for storing: ISO 639-2, without `und` (undetermined).
fn track_language(lang: Option<&str>) -> Option<&str> {
    lang.filter(|l| l.len() == 3 && *l != "und")
}

/// Saves progress. Returns the item's current state.
pub async fn report(
    state: &AppState,
    user_id: Uuid,
    req: &ProgressReport,
) -> AppResult<UserDataDto> {
    let item = items::get(state.db(), req.media_item_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if !matches!(item.kind.as_str(), "movie" | "episode") {
        return Err(AppError::field(
            "media_item_id",
            "only movies and episodes can be played",
        ));
    }
    if req.position_ms < 0 {
        return Err(AppError::field(
            "position_ms",
            "position must not be negative",
        ));
    }
    let file_duration = match req.media_file_id {
        Some(id) => {
            kinovna_db::files::file(state.db(), id)
                .await?
                .filter(|f| f.media_item_id == item.id)
                .ok_or_else(|| {
                    AppError::field("media_file_id", "file does not belong to the item")
                })?
                .duration_ms
        }
        None => None,
    };
    let duration = req.duration_ms.filter(|d| *d > 0).or(file_duration);
    let before = db_playback::state(state.db(), user_id, item.id).await?;
    // start of the file's end credits (from a plugin), if known
    let credits_start = match req.media_file_id {
        Some(id) => kinovna_db::segments::of_file(state.db(), id)
            .await?
            .into_iter()
            .find(|s| s.kind == "credits")
            .map(|s| s.start_ms),
        None => None,
    };
    let finished = watched_rule(state).is_finished(
        req.position_ms,
        duration,
        item.kind == "episode",
        credits_start,
    );
    let now = OffsetDateTime::now_utc();
    // ISO 639-2; `und` (undetermined) is not stored as a preference
    let audio = track_language(req.audio_language.as_deref());
    let subtitle = track_language(req.subtitle_language.as_deref());
    db_playback::save_progress(
        state.db(),
        &Progress {
            user_id,
            item_id: item.id,
            file_id: req.media_file_id,
            // watched ones start from the beginning next time
            position_ms: if finished { 0 } else { req.position_ms },
            duration_ms: duration,
            watched: finished
                || (before.as_ref().is_some_and(|b| b.watched) && req.position_ms == 0),
            audio_language: audio,
            subtitle_language: subtitle,
            now,
        },
    )
    .await?;
    if audio.is_some() {
        let scope = preference_scope(state, &item).await?;
        db_playback::save_preference(
            state.db(),
            user_id,
            scope,
            &TrackPreference {
                audio_language: audio.map(str::to_owned),
                subtitle_language: subtitle.map(str::to_owned),
                subtitles_off: subtitle.is_none(),
            },
            now,
        )
        .await?;
    }

    let file_id = req.media_file_id.unwrap_or_default();
    let position_ms = req.position_ms.max(0) as u64;
    let events = state.events();
    match req.event {
        ProgressEvent::Start => events.publish(
            Some(user_id),
            EventPayload::PlaybackStarted {
                item_id: item.id,
                file_id,
                session_id: req.session_id,
            },
        ),
        ProgressEvent::Stop => events.publish(
            Some(user_id),
            EventPayload::PlaybackStopped {
                item_id: item.id,
                file_id,
                position_ms,
            },
        ),
        ProgressEvent::Progress | ProgressEvent::Pause | ProgressEvent::Seek => {
            let paused = req.event == ProgressEvent::Pause;
            let seeked = req.event == ProgressEvent::Seek;
            // pause and seek matter to integrations, they are not throttled
            if paused || seeked || state.watch_throttle().allow(user_id, item.id) {
                events.publish(
                    Some(user_id),
                    EventPayload::PlaybackProgress {
                        item_id: item.id,
                        file_id,
                        position_ms,
                        paused,
                        seeked,
                    },
                );
            }
        }
    }
    if finished && !before.as_ref().is_some_and(|b| b.watched) {
        events.publish(
            Some(user_id),
            EventPayload::ItemWatched {
                item_id: item.id,
                manual: false,
            },
        );
    }
    let after = db_playback::state(state.db(), user_id, item.id).await?;
    Ok(after.as_ref().map(from_state).unwrap_or_default())
}

/// Manual watched / unwatched; for a series and season for all episodes.
pub async fn set_watched(
    state: &AppState,
    user_id: Uuid,
    item_id: Uuid,
    watched: bool,
) -> AppResult<()> {
    set_watched_by(state, None, user_id, item_id, watched, None).await
}

/// The same on behalf of the extension `origin` (e.g. an import from a service); the extension does not get the event back.
/// `at` = when it happened at the service (orders "Next episode"), `None` = now.
pub async fn set_watched_by(
    state: &AppState,
    origin: Option<&str>,
    user_id: Uuid,
    item_id: Uuid,
    watched: bool,
    at: Option<OffsetDateTime>,
) -> AppResult<()> {
    let item = items::get(state.db(), item_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let targets: Vec<Uuid> = match item.kind.as_str() {
        "series" => items::episodes_of_series(state.db(), item.id)
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect(),
        "season" => items::children(state.db(), item.id)
            .await?
            .into_iter()
            .map(|e| e.id)
            .collect(),
        _ => vec![item.id],
    };
    let now = OffsetDateTime::now_utc();
    db_playback::set_watched(
        state.db(),
        user_id,
        &targets,
        watched,
        at.map_or(now, |t| t.min(now)),
    )
    .await?;
    let payload = if watched {
        EventPayload::ItemWatched {
            item_id,
            manual: true,
        }
    } else {
        EventPayload::ItemUnwatched { item_id }
    };
    match origin {
        Some(origin) => state.events().publish_from(origin, Some(user_id), payload),
        None => state.events().publish(Some(user_id), payload),
    }
    Ok(())
}

/// Watch state for listings: movies and episodes by `playback_state`, series and seasons
/// by the number of unwatched episodes.
pub async fn user_data(
    state: &AppState,
    user_id: Uuid,
    rows: &[ItemRow],
) -> AppResult<HashMap<Uuid, UserDataDto>> {
    let playable: Vec<Uuid> = rows
        .iter()
        .filter(|r| matches!(r.kind.as_str(), "movie" | "episode"))
        .map(|r| r.id)
        .collect();
    let containers: Vec<Uuid> = rows
        .iter()
        .filter(|r| matches!(r.kind.as_str(), "series" | "season"))
        .map(|r| r.id)
        .collect();
    let mut out: HashMap<Uuid, UserDataDto> = db_playback::states(state.db(), user_id, &playable)
        .await?
        .iter()
        .map(|s| (s.media_item_id, from_state(s)))
        .collect();
    // both go through all episodes of the page's series: side by side
    let (counts, started) = tokio::try_join!(
        db_playback::unwatched_counts(state.db(), user_id, &containers),
        db_playback::started_containers(state.db(), user_id, &containers),
    )?;
    let counts: HashMap<Uuid, i64> = counts.into_iter().collect();
    let started: HashSet<Uuid> = started.into_iter().collect();
    for id in containers {
        let unwatched = counts.get(&id).copied().unwrap_or(0);
        out.insert(
            id,
            UserDataDto {
                unwatched_count: Some(unwatched),
                started: started.contains(&id),
                ..Default::default()
            },
        );
    }
    // favorites, want to watch and custom lists (for all item kinds)
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    for (item, list, kind) in kinovna_db::lists::memberships(state.db(), user_id, &ids).await? {
        let data = out.entry(item).or_default();
        match kind.as_str() {
            "favorites" => data.favorite = true,
            "watchlist" => data.watchlist = true,
            _ => data.lists.push(list),
        }
    }
    Ok(out)
}

/// Next episode of a series after the episode `episode` (for "Play next").
pub async fn next_episode(state: &AppState, episode: &ItemRow) -> AppResult<Option<Uuid>> {
    if episode.kind != "episode" {
        return Ok(None);
    }
    let series = preference_scope(state, episode).await?;
    let list = db_playback::playable_episodes(state.db(), series).await?;
    Ok(list
        .iter()
        .position(|e| e.id == episode.id)
        .and_then(|i| list.get(i + 1))
        .map(|e| e.id))
}

/// "Continue watching" threshold from server settings (`playback.resume_min_percent`).
pub fn resume_rule(state: &AppState) -> ResumeRule {
    ResumeRule::from_percent(
        state
            .settings()
            .snapshot()
            .int(setting_keys::RESUME_MIN_PERCENT),
    )
}

/// Watched threshold from server settings (`playback.watched_percent`).
pub fn watched_rule(state: &AppState) -> WatchedRule {
    WatchedRule::from_percent(
        state
            .settings()
            .snapshot()
            .int(setting_keys::WATCHED_PERCENT),
    )
}

/// Next episodes of started series ("Next episode" on the home screen).
pub async fn next_up_items(state: &AppState, user_id: Uuid, limit: u32) -> AppResult<Vec<Uuid>> {
    let rule = resume_rule(state);
    Ok(db_playback::next_up(state.db(), user_id, rule.min_ratio, rule.min_ms, limit).await?)
}
