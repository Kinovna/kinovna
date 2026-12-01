//! Internal event bus. SSE (S9) reads from it
//! and all `EventSink`s from the extension registry. Publishing never blocks the original operation.

use std::sync::Arc;

use kinovna_extensions::ExtensionRegistry;
use kinovna_extensions::events::{DomainEvent, EventPayload};
use tokio::sync::broadcast;
use uuid::Uuid;

const CAPACITY: usize = 1024;

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<DomainEvent>,
    extensions: Arc<ExtensionRegistry>,
}

impl EventBus {
    pub fn new(extensions: Arc<ExtensionRegistry>) -> Self {
        let (tx, _) = broadcast::channel(CAPACITY);
        Self { tx, extensions }
    }

    pub fn publish(&self, user_id: Option<Uuid>, payload: EventPayload) {
        self.publish_event(DomainEvent::new(user_id, payload));
    }

    /// Event caused by the extension `origin` (it is not delivered to it).
    pub fn publish_from(&self, origin: &str, user_id: Option<Uuid>, payload: EventPayload) {
        self.publish_event(DomainEvent::from_extension(origin, user_id, payload));
    }

    fn publish_event(&self, event: DomainEvent) {
        tracing::debug!(kind = ?event.kind(), "event");
        self.extensions.dispatch(&event);
        // Without subscribers it returns an error, which is fine.
        let _ = self.tx.send(event);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DomainEvent> {
        self.tx.subscribe()
    }
}
