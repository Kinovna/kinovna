//! Watching rules (server specification 5.16): when an item is watched and which episode is next.

/// Remaining time below which a movie counts as watched (end credits).
const MOVIE_TAIL_MS: i64 = 3 * 60_000;
const EPISODE_TAIL_MS: i64 = 60_000;
/// Default share of the duration in percent from which an item counts as watched
/// (setting `playback.watched_percent`).
pub const WATCHED_PERCENT: i64 = 90;
/// The "less than X remaining" rule and the credits start apply only from the halfway point (otherwise a short video
/// or wrongly detected credits in the middle would mean watched right away).
const TAIL_MIN_RATIO: f64 = 0.5;

/// When an item is watched (threshold from the server settings).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WatchedRule {
    pub ratio: f64,
}

impl WatchedRule {
    pub fn from_percent(percent: i64) -> Self {
        Self {
            ratio: percent.clamp(50, 100) as f64 / 100.0,
        }
    }

    /// Watched: the position reached the start of the end credits (when the file knows them), otherwise
    /// position ≥ the duration threshold (default 90 %), or less than 3 min (movie) / 1 min (episode) remain.
    pub fn is_finished(
        &self,
        position_ms: i64,
        duration_ms: Option<i64>,
        episode: bool,
        credits_start_ms: Option<i64>,
    ) -> bool {
        let Some(duration) = duration_ms.filter(|d| *d > 0) else {
            return false;
        };
        let position = position_ms.clamp(0, duration);
        let ratio = position as f64 / duration as f64;
        let tail = if episode {
            EPISODE_TAIL_MS
        } else {
            MOVIE_TAIL_MS
        };
        if ratio >= TAIL_MIN_RATIO && duration - position < tail {
            return true;
        }
        match credits_start_ms
            .filter(|c| *c < duration && *c as f64 >= duration as f64 * TAIL_MIN_RATIO)
        {
            Some(credits) => position >= credits,
            None => ratio >= self.ratio,
        }
    }
}

impl Default for WatchedRule {
    fn default() -> Self {
        Self::from_percent(WATCHED_PERCENT)
    }
}

/// Watched by the default threshold (90 %), without knowledge of the credits.
pub fn is_finished(position_ms: i64, duration_ms: Option<i64>, episode: bool) -> bool {
    WatchedRule::default().is_finished(position_ms, duration_ms, episode, None)
}

/// Default share of the duration in percent from which an item counts as partially watched ("Continue
/// watching"); setting `playback.resume_min_percent`.
pub const RESUME_MIN_PERCENT: i64 = 5;
/// Without a known duration: the position from which an item counts as partially watched.
pub const RESUME_MIN_MS: i64 = 5 * 60_000;

/// Partially-watched threshold from the settings (percent of duration, 0 = any started item).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResumeRule {
    pub min_ratio: f64,
    /// Without a known duration.
    pub min_ms: i64,
}

impl ResumeRule {
    pub fn from_percent(percent: i64) -> Self {
        let percent = percent.clamp(0, 100);
        Self {
            min_ratio: percent as f64 / 100.0,
            // 0 % = anything started, even without a known duration
            min_ms: if percent == 0 { 1 } else { RESUME_MIN_MS },
        }
    }

    /// Partially watched: the position is at least the given share of the duration (without a duration at least 5 min). Shorter peeks
    /// (starting for a minute, importing "started" titles from a service) do not belong in "Continue watching".
    pub fn is_resumable(&self, position_ms: i64, duration_ms: Option<i64>) -> bool {
        if position_ms <= 0 {
            return false;
        }
        match duration_ms.filter(|d| *d > 0) {
            Some(duration) => position_ms as f64 >= duration as f64 * self.min_ratio,
            None => position_ms >= self.min_ms,
        }
    }
}

impl Default for ResumeRule {
    fn default() -> Self {
        Self::from_percent(RESUME_MIN_PERCENT)
    }
}

/// Partially watched by the default threshold (5 %).
pub fn is_resumable(position_ms: i64, duration_ms: Option<i64>) -> bool {
    ResumeRule::default().is_resumable(position_ms, duration_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = 60_000;

    #[test]
    fn finished_by_ratio_or_remaining_time() {
        let movie = Some(120 * MIN);
        assert!(!is_finished(100 * MIN, movie, false));
        assert!(is_finished(108 * MIN, movie, false), "90 %");
        assert!(is_finished(118 * MIN, movie, false));
        let episode = Some(45 * MIN);
        assert!(!is_finished(40 * MIN, episode, true));
        assert!(
            is_finished(44 * MIN + 30_000, episode, true),
            "under a minute left"
        );
        // short video: the end counts only from the halfway point
        assert!(!is_finished(10_000, Some(2 * MIN), false));
        assert!(is_finished(70_000, Some(2 * MIN), false));
        assert!(!is_finished(10 * MIN, None, false), "unknown duration");
        assert!(!is_finished(10 * MIN, Some(0), false));
    }

    #[test]
    fn credits_and_configured_threshold() {
        // MobLand S2E8: 42.6 min, stopped 3 min before the end
        let episode = Some(2_559_328);
        let stop = 2_559_328 - 3 * MIN;
        assert!(is_finished(stop, episode, true), "90 % by default");
        let strict = WatchedRule::from_percent(95);
        assert!(!strict.is_finished(stop, episode, true, None));
        assert!(
            strict.is_finished(2_559_328 - 50_000, episode, true, None),
            "under a minute left"
        );
        // known credits decide instead of the percentage
        let credits = Some(2_559_328 - 2 * MIN);
        assert!(!WatchedRule::default().is_finished(stop, episode, true, credits));
        assert!(WatchedRule::default().is_finished(stop + MIN + 1, episode, true, credits));
        // credits in the first half (wrong detection) are not used
        assert!(!strict.is_finished(20 * MIN, episode, true, Some(10 * MIN)));
    }

    #[test]
    fn resumable_from_five_percent() {
        assert!(
            !is_resumable(60_000, Some(120 * MIN)),
            "a minute of a movie"
        );
        assert!(is_resumable(6 * MIN, Some(120 * MIN)));
        assert!(is_resumable(2 * MIN, Some(24 * MIN)), "episode");
        assert!(!is_resumable(4 * MIN, None));
        assert!(is_resumable(5 * MIN, None));
    }

    #[test]
    fn resumable_threshold_from_settings() {
        let one = ResumeRule::from_percent(1);
        assert!(one.is_resumable(72_000, Some(120 * MIN)), "1 %");
        assert!(!one.is_resumable(60_000, Some(120 * MIN)));
        let any = ResumeRule::from_percent(0);
        assert!(any.is_resumable(1_000, Some(120 * MIN)));
        assert!(any.is_resumable(1_000, None));
        assert!(!any.is_resumable(0, Some(120 * MIN)), "not started");
    }
}
