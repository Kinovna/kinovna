//! Access until (subscription): a user with an `access_until` date plays until that date plus the grace
//! from the setting `auth.access_grace_days`. Without a date there is no limit. Controlled by an administrator or plugin
//! (e.g. bank payments) via the host API.

use kinovna_db::users::UserRow;
use kinovna_domain::settings::keys;
use time::{Duration, OffsetDateTime};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// When playback ends: the access date plus grace (`None` = unlimited).
pub fn blocks_at(state: &AppState, until: Option<OffsetDateTime>) -> Option<OffsetDateTime> {
    let grace = state.settings().snapshot().int(keys::ACCESS_GRACE_DAYS);
    until.map(|u| u + Duration::days(grace))
}

/// The user's access has expired (including grace)?
pub fn expired(state: &AppState, user: &UserRow) -> bool {
    blocks_at(state, user.access_until).is_some_and(|at| at <= OffsetDateTime::now_utc())
}

/// Page where the user renews access (from settings, `None` = not filled in).
pub fn renew_link(state: &AppState) -> Option<String> {
    let link = state.settings().snapshot().str(keys::ACCESS_RENEW_LINK);
    let link = link.trim();
    link.starts_with('/').then(|| link.to_owned())
}

/// Playback only with valid access (otherwise `402 access_expired`).
pub fn require(state: &AppState, user: &UserRow) -> AppResult<()> {
    if expired(state, user) {
        Err(AppError::AccessExpired)
    } else {
        Ok(())
    }
}
