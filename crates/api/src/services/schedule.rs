//! Scheduler based on a cron expression from settings (in the server's local time, like Jellyfin). The expression is read on every check (hot reload);
//! an empty expression = manual start only.

use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, Local};

pub(crate) const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Next run according to the cron expression (`None` = empty or invalid expression).
pub(crate) fn next_run(key: &str, expr: &str, after: DateTime<Local>) -> Option<DateTime<Local>> {
    if expr.trim().is_empty() {
        return None;
    }
    match cron::Schedule::from_str(expr.trim()) {
        Ok(schedule) => schedule.after(&after).next(),
        Err(e) => {
            tracing::warn!(error = %e, schedule = key, expr, "invalid cron expression");
            None
        }
    }
}
