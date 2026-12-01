//! Live events for clients over SSE (server spec 5.18): jobs and their progress, new
//! findings, item and file changes. The event format is the same as for extensions
//! (`DomainEvent`).

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::State;
use axum::response::sse::{Event, KeepAlive, Sse};
use futures_util::Stream;
use futures_util::stream;
use kinovna_db::users;
use std::sync::Arc;

use kinovna_domain::permissions::{PermissionSet, keys};
use kinovna_extensions::events::{DomainEvent, EventKind};
use tokio::sync::broadcast::error::RecvError;
use tokio::time::Instant;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::Problem;
use crate::state::AppState;

pub const TAG: &str = "events";

/// How often to verify that the user may still subscribe (a disabled account ends the connection).
const RECHECK: Duration = Duration::from_secs(60);
const KEEP_ALIVE: Duration = Duration::from_secs(15);

/// Events that a regular user also receives (about the library); others only their own.
const PUBLIC: &[EventKind] = &[
    EventKind::ItemAdded,
    EventKind::ItemUpdated,
    EventKind::ItemRemoved,
];

/// Permissions with which a user sees all events (jobs, findings, file changes…).
const SEES_ALL: &[&str] = &[
    keys::SYSTEM_INFO,
    keys::LIBRARY_ADD,
    keys::LIBRARY_EDIT,
    keys::LIBRARY_DELETE,
    keys::LIBRARY_PENDING,
    keys::TASKS_RUN,
    keys::STORAGE_MANAGE,
];

/// May the user see the event? Admins see everything, others library changes and their own events.
/// Notifications are seen only by the recipient (not even an admin).
pub fn visible(event: &DomainEvent, user_id: Uuid, perms: &PermissionSet) -> bool {
    if event.kind() == EventKind::NotificationCreated {
        return event.user_id == Some(user_id);
    }
    SEES_ALL.iter().any(|k| perms.allows(k))
        || PUBLIC.contains(&event.kind())
        || event.user_id == Some(user_id)
}

/// Event of a list the user sees through sharing (changes of other people's shared lists).
async fn shared_list(state: &AppState, event: &DomainEvent, user_id: Uuid) -> bool {
    use kinovna_extensions::events::EventPayload as P;
    let list_id = match &event.payload {
        P::ListUpdated { list_id, .. }
        | P::ListItemAdded { list_id, .. }
        | P::ListItemRemoved { list_id, .. } => *list_id,
        _ => return false,
    };
    crate::services::lists::can_read(state, user_id, list_id).await
}

struct Subscription {
    state: AppState,
    rx: tokio::sync::broadcast::Receiver<DomainEvent>,
    user_id: Uuid,
    perms: Arc<PermissionSet>,
    checked: Instant,
}

impl Subscription {
    async fn allowed(&mut self) -> bool {
        if self.checked.elapsed() < RECHECK {
            return true;
        }
        self.checked = Instant::now();
        if !matches!(users::get(self.state.db(), self.user_id).await, Ok(Some(u)) if !u.disabled) {
            return false;
        }
        // a role change takes effect in an open connection too
        match crate::services::roles::of_user(&self.state, self.user_id).await {
            Ok(Some((_, rights))) => {
                self.perms = rights.perms;
                true
            }
            _ => false,
        }
    }
}

/// Event stream (`text/event-stream`). Each message has `event` = kind (`job_progress`,
/// `pending_added`, `item_updated`, ...), `id` = event ID and `data` = the whole `DomainEvent` as JSON.
/// On overflow the client receives `event: resync` and should reload its data. Sign in via
/// `Authorization: Bearer`; a regular user receives only library changes and their own events.
#[utoipa::path(
    get,
    path = "/events",
    tag = TAG,
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Server-sent events", content_type = "text/event-stream"),
        (status = 401, body = Problem)
    )
)]
pub async fn events(
    State(state): State<AppState>,
    auth: AuthUser,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let sub = Subscription {
        rx: state.events().subscribe(),
        state,
        user_id: auth.user_id,
        perms: auth.perms,
        checked: Instant::now(),
    };
    let stream = stream::unfold(sub, |mut sub| async move {
        loop {
            if !sub.allowed().await {
                return None;
            }
            let event = match tokio::time::timeout(RECHECK, sub.rx.recv()).await {
                Err(_) => continue,
                Ok(Ok(event)) => event,
                Ok(Err(RecvError::Lagged(skipped))) => {
                    tracing::debug!(skipped, "sse client lagged");
                    let resync = Event::default().event("resync").data("{}");
                    return Some((Ok(resync), sub));
                }
                Ok(Err(RecvError::Closed)) => return None,
            };
            if !visible(&event, sub.user_id, &sub.perms)
                && !shared_list(&sub.state, &event, sub.user_id).await
            {
                continue;
            }
            let kind = serde_json::to_value(event.kind())
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            let data = serde_json::to_string(&event).expect("event serializes");
            let message = Event::default()
                .event(kind)
                .id(event.id.to_string())
                .data(data);
            return Some((Ok(message), sub));
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinovna_extensions::events::EventPayload;

    #[test]
    fn notifications_reach_only_their_recipient() {
        let recipient = Uuid::from_u128(1);
        let admin = Uuid::from_u128(2);
        let event = DomainEvent::new(
            Some(recipient),
            EventPayload::NotificationCreated {
                notification_id: Uuid::from_u128(3),
            },
        );
        let everything = PermissionSet::new(vec!["*".into()]);
        assert!(visible(&event, recipient, &PermissionSet::default()));
        assert!(!visible(&event, admin, &everything), "not even an admin");
    }
}
