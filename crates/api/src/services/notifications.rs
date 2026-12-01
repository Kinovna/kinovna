//! User notifications: storage, live delivery (SSE `notification_created`) and sending
//! from plugins (`host.notifications.send`).

use std::collections::BTreeSet;

use kinovna_db::notifications::{self as db, NewNotification};
use kinovna_db::users;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::notify::{BODY_MAX, Notifier, Notify, TITLE_MAX, valid_link};
use kinovna_extensions::{ExtResult, async_trait};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::roles;
use crate::state::AppState;

/// How many notifications are kept per user (older ones are deleted).
pub const KEEP: u32 = 200;

fn shorten(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

/// Recipients: selected users and everyone with the permission, without disabled ones and `except`.
async fn recipients(state: &AppState, notify: &Notify) -> AppResult<BTreeSet<Uuid>> {
    let mut out = BTreeSet::new();
    for user in users::list(state.db()).await? {
        if user.disabled || notify.except.contains(&user.id) {
            continue;
        }
        let chosen = notify.users.contains(&user.id);
        let permitted = match notify.permission.as_deref() {
            Some(permission) if !chosen => roles::of_user(state, user.id)
                .await?
                .is_some_and(|(_, rights)| rights.perms.allows(permission)),
            _ => false,
        };
        if chosen || permitted {
            out.insert(user.id);
        }
    }
    Ok(out)
}

/// Saves the notification for each recipient and announces it; returns the number of recipients.
pub async fn send(state: &AppState, source: &str, notify: Notify) -> AppResult<u32> {
    let title = shorten(&notify.title, TITLE_MAX);
    if title.is_empty() {
        return Err(AppError::BadRequest("title is required".into()));
    }
    let body = notify
        .body
        .as_deref()
        .map(|b| shorten(b, BODY_MAX))
        .filter(|b| !b.is_empty());
    let link = match notify
        .link
        .as_deref()
        .map(str::trim)
        .filter(|l| !l.is_empty())
    {
        Some(link) if !valid_link(link) => {
            return Err(AppError::BadRequest(
                "link must be a path inside Kinovna".into(),
            ));
        }
        other => other.map(str::to_owned),
    };
    let now = OffsetDateTime::now_utc();
    let mut sent = 0;
    for user_id in recipients(state, &notify).await? {
        let id = Uuid::now_v7();
        db::insert(
            state.db(),
            &NewNotification {
                id,
                user_id,
                source,
                title: &title,
                body: body.as_deref(),
                link: link.as_deref(),
                now,
            },
        )
        .await?;
        db::prune(state.db(), user_id, KEEP).await?;
        state.events().publish(
            Some(user_id),
            EventPayload::NotificationCreated {
                notification_id: id,
            },
        );
        sent += 1;
    }
    Ok(sent)
}

/// Notifications from plugins. A plugin may target by permission only its own (`plugin.<id>.*`).
pub struct HostNotifier(pub AppState);

#[async_trait]
impl Notifier for HostNotifier {
    async fn notify(&self, source: &str, notify: Notify) -> ExtResult<u32> {
        send(&self.0, source, notify)
            .await
            .map_err(AppError::into_ext)
    }
}
