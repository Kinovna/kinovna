//! Request limits of a signed-in user: library pages (`GET /items`) and all API requests per minute. An
//! app that walks the whole library over and over must not slow down the others.
//!
//! A request over the limit is not rejected but waits for its turn: third-party apps often do not handle
//! `429` and would be left with half of the library. Only when the queue is too long (many requests at
//! once) it is rejected with `Retry-After`.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::Method;
use axum::http::request::Parts;
use kinovna_domain::settings::keys;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::roles;
use crate::state::AppState;

/// Longest wait; clients usually give up after 10 s.
const MAX_WAIT: Duration = Duration::from_secs(8);
const MINUTE: Duration = Duration::from_secs(60);
/// From this many users the idle ones are dropped from memory.
const SWEEP_FROM: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Bucket {
    Lists,
    All,
}

/// When the next request of a user is due (GCRA: one number per bucket instead of a list of times).
#[derive(Default)]
pub struct RateLimits(Mutex<HashMap<(Uuid, Bucket), Instant>>);

impl RateLimits {
    /// Counts a request and returns how long it has to wait. `Err` = the queue is full (not counted), try
    /// again after the returned time. Half of the minute's limit passes at once, the rest evenly.
    fn take(
        &self,
        key: (Uuid, Bucket),
        per_minute: u32,
        now: Instant,
    ) -> Result<Duration, Duration> {
        let step = MINUTE / per_minute;
        let burst = step * (per_minute / 2);
        let mut due = self.0.lock().expect("rate limits");
        if due.len() >= SWEEP_FROM {
            due.retain(|_, at| *at > now);
        }
        let at = due.get(&key).copied().unwrap_or(now).max(now);
        let wait = (at - now).saturating_sub(burst);
        if wait > MAX_WAIT {
            return Err(wait);
        }
        due.insert(key, at + step);
        Ok(wait)
    }
}

/// What the request counts into. Playback, images, sign-in, live events and uploads have no limit: they
/// come in large numbers from every normal client and waiting would be noticeable.
fn buckets(method: &Method, path: &str) -> &'static [Bucket] {
    let path = path.strip_prefix(crate::API_PREFIX).unwrap_or(path);
    let section = path.trim_start_matches('/').split('/').next();
    match section {
        Some("stream" | "hls" | "images" | "playback" | "auth" | "events" | "uploads") => &[],
        _ if path.ends_with("/image") => &[],
        _ if *method == Method::GET && path.trim_end_matches('/') == "/items" => {
            &[Bucket::Lists, Bucket::All]
        }
        _ => &[Bucket::All],
    }
}

/// A program on this machine calls the API directly: a plugin on behalf of its clients (the Jellyfin API reads
/// the whole library for one screen of a Jellyfin app). Requests through a reverse proxy on the same machine
/// are from outside; the proxy says so in the header.
fn from_this_machine(parts: &Parts) -> bool {
    let local = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(peer)| peer.ip().to_canonical().is_loopback());
    local
        && !["x-forwarded-for", "forwarded", "x-real-ip"]
            .iter()
            .any(|name| parts.headers.contains_key(*name))
}

/// The request was already counted (a handler may ask for the user more than once).
#[derive(Clone, Copy)]
struct Counted;

/// Waits until the user's request may continue.
pub async fn wait_turn(state: &AppState, parts: &mut Parts, user_id: Uuid) -> AppResult<()> {
    if parts.extensions.insert(Counted).is_some() {
        return Ok(());
    }
    let buckets = buckets(&parts.method, parts.uri.path());
    if buckets.is_empty() || from_this_machine(parts) {
        return Ok(());
    }
    let own = roles::limits(state, user_id).await?.list_rate;
    if own == Some(0) {
        return Ok(());
    }
    let settings = state.settings().snapshot();
    let limit = |key: &str| u32::try_from(settings.int(key)).unwrap_or(0);
    let mut wait = Duration::ZERO;
    for &bucket in buckets {
        let per_minute = match bucket {
            Bucket::Lists => own.unwrap_or_else(|| limit(keys::API_LISTS_PER_MINUTE)),
            Bucket::All => limit(keys::API_REQUESTS_PER_MINUTE),
        };
        if per_minute == 0 {
            continue;
        }
        match state
            .rate_limits()
            .take((user_id, bucket), per_minute, Instant::now())
        {
            Ok(w) => wait = wait.max(w),
            Err(w) => {
                return Err(AppError::TooManyRequests {
                    retry_after_secs: w.as_secs() + 1,
                });
            }
        }
    }
    if !wait.is_zero() {
        // visible in the request record: a slow answer is then not mistaken for a slow server
        tracing::Span::current().record("waited_ms", wait.as_millis() as u64);
        tokio::time::sleep(wait).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_passes_at_once_then_evenly() {
        let limits = RateLimits::default();
        let key = (Uuid::nil(), Bucket::Lists);
        let now = Instant::now();
        for _ in 0..=30 {
            assert_eq!(limits.take(key, 60, now), Ok(Duration::ZERO));
        }
        assert_eq!(limits.take(key, 60, now), Ok(Duration::from_secs(1)));
        assert_eq!(limits.take(key, 60, now), Ok(Duration::from_secs(2)));
        // another user and another bucket are not affected
        let other = (Uuid::from_u128(1), Bucket::Lists);
        assert_eq!(limits.take(other, 60, now), Ok(Duration::ZERO));
        // after a while of silence everything passes again
        let later = now + MINUTE;
        assert_eq!(limits.take(key, 60, later), Ok(Duration::ZERO));
    }

    #[test]
    fn long_queue_is_rejected_and_not_counted() {
        let limits = RateLimits::default();
        let key = (Uuid::nil(), Bucket::All);
        let now = Instant::now();
        let passed = (0..500)
            .filter(|_| limits.take(key, 60, now).is_ok())
            .count();
        assert_eq!(passed, 39, "31 at once + 8 waiting");
        assert!(limits.take(key, 60, now).is_err());
        // rejected requests did not make the queue longer
        let soon = now + Duration::from_secs(2);
        assert!(limits.take(key, 60, soon).is_ok());
        // the lowest limit has no division by zero and no burst
        assert_eq!(
            limits.take((Uuid::from_u128(2), Bucket::All), 1, now),
            Ok(Duration::ZERO)
        );
    }

    #[test]
    fn playback_and_images_are_not_limited() {
        let of = |m: Method, p: &str| buckets(&m, p).to_vec();
        let both = vec![Bucket::Lists, Bucket::All];
        assert_eq!(of(Method::GET, "/api/v1/items"), both);
        assert_eq!(of(Method::GET, "/api/v1/items/x"), vec![Bucket::All]);
        assert_eq!(of(Method::GET, "/api/v1/home"), vec![Bucket::All]);
        for path in [
            "/api/v1/stream/x",
            "/api/v1/stream/x/download",
            "/api/v1/images/x",
            "/api/v1/people/x/image",
            "/api/v1/playback/progress",
            "/api/v1/auth/refresh",
            "/api/v1/events",
            "/api/v1/uploads/x",
        ] {
            assert_eq!(of(Method::GET, path), vec![], "{path}");
        }
    }
}
