//! How many videos an account may play at once (setting `playback.max_streams_per_user`, an exception per
//! user). All profiles of an account count together, otherwise switching the profile would bypass it.
//!
//! A video plays on a device from the playback plan and as long as the device reports progress (clients do
//! every ~10 s). One device = one video: starting the next episode replaces the previous one. The state is
//! in memory only; after a server restart it fills up again from the reports.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::{i18n, roles};
use crate::state::AppState;

/// A device that has not reported for this long no longer plays (closed app, long pause, lost network).
const SILENT_AFTER: Duration = Duration::from_secs(45);

/// Playing devices by account and when they were last heard from.
#[derive(Default)]
pub struct ActiveStreams(Mutex<HashMap<Uuid, HashMap<Uuid, Instant>>>);

impl ActiveStreams {
    /// Takes a place for the device. `false` = `max` other devices already play (0 = unlimited).
    fn start(&self, account: Uuid, device: Uuid, max: u32, now: Instant) -> bool {
        let mut accounts = self.0.lock().expect("active streams");
        accounts.retain(|_, devices| {
            devices.retain(|_, seen| now.duration_since(*seen) < SILENT_AFTER);
            !devices.is_empty()
        });
        let devices = accounts.entry(account).or_default();
        let others = devices.keys().filter(|d| **d != device).count();
        if max > 0 && others >= max as usize {
            return false;
        }
        devices.insert(device, now);
        true
    }

    fn report(&self, account: Uuid, device: Uuid, stopped: bool, now: Instant) {
        let mut accounts = self.0.lock().expect("active streams");
        let devices = accounts.entry(account).or_default();
        if stopped {
            devices.remove(&device);
        } else {
            devices.insert(device, now);
        }
    }
}

/// Before playback starts: `409 stream_limit` when the account already plays the most videos allowed.
pub async fn start(state: &AppState, user_id: Uuid, device_id: Uuid) -> AppResult<()> {
    let limits = roles::limits(state, user_id).await?;
    let max = limits.max_streams.unwrap_or_else(|| {
        let general = state
            .settings()
            .snapshot()
            .int(kinovna_domain::settings::keys::MAX_STREAMS_PER_USER);
        u32::try_from(general).unwrap_or(0)
    });
    let account = limits.account_id;
    if state
        .active_streams()
        .start(account, device_id, max, Instant::now())
    {
        return Ok(());
    }
    tracing::info!(%account, max, "playback refused: too many videos at once");
    Err(AppError::StreamLimit(message(
        &i18n::user_language(state, user_id).await?,
        max,
    )))
}

/// Progress report from a device: it still plays, or has just stopped. A running video is never interrupted.
pub async fn report(
    state: &AppState,
    user_id: Uuid,
    device_id: Uuid,
    stopped: bool,
) -> AppResult<()> {
    let account = roles::limits(state, user_id).await?.account_id;
    state
        .active_streams()
        .report(account, device_id, stopped, Instant::now());
    Ok(())
}

/// Text for the viewer: already released apps show the detail of an error code they do not know.
fn message(lang: &str, max: u32) -> String {
    match lang {
        "cs" => format!(
            "Na tomto účtu už se přehrává nejvyšší povolený počet videí ({max}). Zastavte přehrávání na jiném zařízení a zkuste to za chvíli znovu."
        ),
        "sk" => format!(
            "Na tomto účte sa už prehráva najvyšší povolený počet videí ({max}). Zastavte prehrávanie na inom zariadení a skúste to o chvíľu znova."
        ),
        _ => format!(
            "This account is already playing the highest allowed number of videos ({max}). Stop playback on another device and try again in a moment."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: Uuid = Uuid::from_u128(1);

    fn device(n: u128) -> Uuid {
        Uuid::from_u128(100 + n)
    }

    #[test]
    fn counts_devices_that_play() {
        let s = ActiveStreams::default();
        let now = Instant::now();
        for n in 0..3 {
            assert!(s.start(HOME, device(n), 3, now));
        }
        assert!(!s.start(HOME, device(3), 3, now), "the fourth is refused");
        // the next episode on a playing device, another account, no limit
        assert!(s.start(HOME, device(0), 3, now));
        assert!(s.start(Uuid::from_u128(2), device(9), 3, now));
        assert!(s.start(HOME, device(4), 0, now));
    }

    #[test]
    fn stopped_and_silent_devices_free_their_place() {
        let s = ActiveStreams::default();
        let now = Instant::now();
        assert!(s.start(HOME, device(0), 1, now));
        assert!(!s.start(HOME, device(1), 1, now));
        s.report(HOME, device(0), true, now);
        assert!(s.start(HOME, device(1), 1, now));
        // device 1 keeps reporting, so it holds its place; then it goes silent
        let later = now + Duration::from_secs(40);
        s.report(HOME, device(1), false, later);
        assert!(!s.start(HOME, device(2), 1, later + Duration::from_secs(40)));
        assert!(s.start(HOME, device(2), 1, later + SILENT_AFTER));
    }
}
