//! Account profiles and parental control: which titles are locked in a profile, account PIN verification
//! (with attempt limiting) and unlocking a title for a time.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use kinovna_db::profiles::{self as db, ProfileRow, Restriction};
use kinovna_db::visibility::{HiddenLocks, Visibility};
use kinovna_domain::auth::{hash_password, verify_password};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// How long a PIN unlock of a title is valid.
pub const UNLOCK_FOR: time::Duration = time::Duration::hours(4);
/// How many wrong PINs an account may enter during `LOCKOUT`.
const MAX_ATTEMPTS: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(10 * 60);

/// Wrong PIN attempts by account: count and window start.
static ATTEMPTS: LazyLock<Mutex<HashMap<Uuid, (u32, Instant)>>> = LazyLock::new(Default::default);

/// Profile of the signed-in user.
pub async fn profile(state: &AppState, user_id: Uuid) -> AppResult<ProfileRow> {
    db::get(state.db(), user_id)
        .await?
        .ok_or_else(|| AppError::unauthorized("invalid_token", "user does not exist"))
}

/// Profile restrictions (the account's main user is unrestricted).
pub async fn restriction(state: &AppState, user_id: Uuid) -> AppResult<Restriction> {
    Ok(db::get(state.db(), user_id)
        .await?
        .map(|p| p.restriction())
        .unwrap_or_default())
}

/// How long a profile's hiding of locked titles is cached (profile edits invalidate it immediately).
const HIDDEN_TTL: Duration = Duration::from_secs(60);

/// Restriction of a profile that hides locked titles (`None` = nothing hidden) and when it was loaded.
type HiddenEntry = (Option<Restriction>, Instant);

static HIDDEN: LazyLock<Mutex<HashMap<Uuid, HiddenEntry>>> = LazyLock::new(Default::default);

/// After a profile's restriction changes or the profile is deleted.
pub fn invalidate(user_id: Uuid) {
    HIDDEN.lock().expect("hidden locks").remove(&user_id);
}

/// Content the user sees: the role's visibility, plus leaving out titles locked by the profile's parental
/// lock when the profile hides them (#62).
pub async fn content(
    state: &AppState,
    user_id: Uuid,
    role: Arc<Visibility>,
) -> AppResult<Arc<Visibility>> {
    let cached = HIDDEN
        .lock()
        .expect("hidden locks")
        .get(&user_id)
        .filter(|(_, at)| at.elapsed() < HIDDEN_TTL)
        .map(|(r, _)| r.clone());
    let hidden = match cached {
        Some(r) => r,
        None => {
            let r = restriction(state, user_id).await?;
            let r = (!r.is_none() && r.hide_locked).then_some(r);
            HIDDEN
                .lock()
                .expect("hidden locks")
                .insert(user_id, (r.clone(), Instant::now()));
            r
        }
    };
    Ok(match hidden {
        None => role,
        Some(restriction) => Arc::new(Visibility {
            hidden_locks: Some(HiddenLocks {
                user_id,
                restriction,
                now: OffsetDateTime::now_utc(),
            }),
            ..(*role).clone()
        }),
    })
}

/// Which of the items are locked in the profile.
pub async fn locked(state: &AppState, user_id: Uuid, ids: &[Uuid]) -> AppResult<HashSet<Uuid>> {
    let r = restriction(state, user_id).await?;
    if r.is_none() {
        return Ok(HashSet::new());
    }
    Ok(db::locked_ids(state.db(), user_id, ids, &r, OffsetDateTime::now_utc()).await?)
}

/// A locked title does not play (`pin_required`) until the PIN unlocks it.
pub async fn require_unlocked(state: &AppState, user_id: Uuid, item_id: Uuid) -> AppResult<()> {
    if locked(state, user_id, &[item_id]).await?.is_empty() {
        Ok(())
    } else {
        Err(AppError::PinRequired)
    }
}

/// PIN: 4–8 digits.
pub fn validate_pin(pin: &str) -> Result<(), &'static str> {
    if (4..=8).contains(&pin.len()) && pin.chars().all(|c| c.is_ascii_digit()) {
        Ok(())
    } else {
        Err("PIN must have 4 to 8 digits")
    }
}

pub async fn hash_pin(pin: String) -> AppResult<String> {
    tokio::task::spawn_blocking(move || hash_password(&pin))
        .await
        .map_err(AppError::internal)?
        .map_err(AppError::internal)
}

/// Verifies the account PIN. After `MAX_ATTEMPTS` wrong attempts, further ones are rejected for `LOCKOUT`.
pub async fn verify_pin(state: &AppState, account_id: Uuid, pin: String) -> AppResult<()> {
    let blocked = {
        let mut attempts = ATTEMPTS.lock().expect("pin attempts");
        attempts.retain(|_, (_, since)| since.elapsed() < LOCKOUT);
        attempts
            .get(&account_id)
            .is_some_and(|(count, _)| *count >= MAX_ATTEMPTS)
    };
    if blocked {
        return Err(AppError::Busy {
            detail: "too many wrong PIN attempts, try again later".into(),
            retry_after_secs: LOCKOUT.as_secs(),
        });
    }
    let hash = db::pin_hash(state.db(), account_id)
        .await?
        .ok_or_else(|| AppError::Conflict("the account has no PIN set".into()))?;
    let valid = tokio::task::spawn_blocking(move || verify_password(&pin, &hash))
        .await
        .map_err(AppError::internal)?;
    let mut attempts = ATTEMPTS.lock().expect("pin attempts");
    if valid {
        attempts.remove(&account_id);
        Ok(())
    } else {
        let entry = attempts.entry(account_id).or_insert((0, Instant::now()));
        entry.0 += 1;
        Err(AppError::field("pin", "wrong PIN"))
    }
}

/// Unlocks the item's title (movie or series) in the profile for `UNLOCK_FOR`.
pub async fn unlock(state: &AppState, user_id: Uuid, item_id: Uuid) -> AppResult<OffsetDateTime> {
    let title = db::root_title(state.db(), item_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let now = OffsetDateTime::now_utc();
    db::prune_unlocks(state.db(), now).await?;
    let until = now + UNLOCK_FOR;
    db::unlock(state.db(), user_id, title, until).await?;
    Ok(until)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_is_four_to_eight_digits() {
        assert!(validate_pin("1234").is_ok());
        assert!(validate_pin("12345678").is_ok());
        assert!(validate_pin("123").is_err());
        assert!(validate_pin("123456789").is_err());
        assert!(validate_pin("12a4").is_err());
    }
}
