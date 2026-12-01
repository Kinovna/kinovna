//! Client apps: latest release, so clients can offer an update.

use axum::Json;
use axum::extract::State;

use crate::auth::AuthUser;
use crate::error::AppResult;
use crate::services::client_releases::{self, ClientRelease};
use crate::state::AppState;

pub const TAG: &str = "clients";

/// Latest release of the client apps (from GitHub, the server keeps it in memory for an hour).
/// `null` when the release could not be determined.
#[utoipa::path(
    get,
    path = "/clients/latest",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Option<ClientRelease>))
)]
pub async fn latest(
    State(state): State<AppState>,
    _user: AuthUser,
) -> AppResult<Json<Option<ClientRelease>>> {
    Ok(Json(client_releases::latest(&state).await))
}
