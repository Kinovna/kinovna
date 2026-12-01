//! Continue from another device: when playback starts, the server concurrently asks the extensions
//! that know the watch positions (Histra, Trakt…). A newer position than the one in Kinovna wins and is
//! also saved locally (the "Continue watching" row). A slow service does not delay the start (timeout).

use std::time::Duration;

use futures_util::future::join_all;
use kinovna_db::playback::StateRow;
use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::with_timeout;
use uuid::Uuid;

use crate::services::library_host::HostLibrary;
use crate::state::AppState;

/// Overall limit for service responses.
const LIMIT: Duration = Duration::from_millis(2500);
/// Positions near the end are ignored (the title is basically finished).
const NEAR_END: f64 = 0.95;
/// A position that differs from the local one by less is ours (the service got it from Kinovna).
const SAME_POSITION_MS: i64 = 15_000;

/// Newer position from a service: (position, service name).
pub struct Remote {
    pub position_ms: i64,
    pub source: String,
}

/// Asks the services for the title position; returns it only when it is newer than the local state.
pub async fn remote(
    state: &AppState,
    user_id: Uuid,
    item_id: Uuid,
    saved: Option<&StateRow>,
) -> Option<Remote> {
    let providers = state.extensions().resume_providers();
    if providers.is_empty() {
        return None;
    }
    let library = HostLibrary(state.clone());
    let info = library.item(item_id).await.ok().flatten()?;
    let duration = info.duration_ms.filter(|d| *d > 0);
    let answers = join_all(providers.iter().map(|p| {
        let info = &info;
        async move {
            match with_timeout(LIMIT, p.position(user_id, info)).await {
                Ok(position) => position.map(|pos| (p, pos)),
                Err(err) => {
                    tracing::debug!(provider = p.id(), error = %err, "resume position unavailable");
                    None
                }
            }
        }
    }))
    .await;
    let local_at = saved.map(|s| s.updated_at);
    let local_position = saved.filter(|s| !s.watched).map(|s| s.position_ms);
    let (provider, best) = answers
        .into_iter()
        .flatten()
        .filter(|(_, pos)| pos.position_ms > 0)
        .filter(|(_, pos)| duration.is_none_or(|d| (pos.position_ms as f64) < d as f64 * NEAR_END))
        .filter(|(_, pos)| local_at.is_none_or(|at| pos.updated_at > at))
        .filter(|(_, pos)| {
            local_position.is_none_or(|l| (pos.position_ms as i64 - l).abs() > SAME_POSITION_MS)
        })
        .max_by_key(|(_, pos)| pos.updated_at)?;
    // save locally so the title is in "Continue watching" even without another sync
    if let Err(err) = library
        .set_position(provider.id(), user_id, item_id, best.position_ms)
        .await
    {
        tracing::warn!(%item_id, error = %err, "cannot store resume position");
    }
    tracing::info!(
        %item_id,
        provider = provider.id(),
        position_ms = best.position_ms,
        at = %best.updated_at.format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "resuming from another device"
    );
    Some(Remote {
        position_ms: best.position_ms as i64,
        source: provider.name().to_owned(),
    })
}
