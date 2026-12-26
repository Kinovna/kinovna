//! Watching and the home screen (server spec 5.16, plugin extensibility docs ch. 5)
//! and item actions from extensions (`ItemActionProvider`).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use kinovna_db::items::{self, ItemRow};
use kinovna_domain::permissions::plugin_use;
use kinovna_extensions::ui::{TrackTarget, UI_VERSION};
use kinovna_extensions::with_timeout;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::routes::items::{ItemSummaryDto, summaries};
use crate::services::external_ids::item_ref;
use crate::services::home::{self, HomeLayout};
use crate::services::watch::{self, ProgressReport, UserDataDto};
use crate::state::AppState;

pub const TAG: &str = "watch";

/// Playback progress report (every 10 s, on pause, seek and end). Watched is
/// evaluated on the server (≥ 90 % or less than 3 min left for a movie / 1 min for an episode).
#[utoipa::path(
    put,
    path = "/playback/progress",
    tag = TAG,
    security(("bearer" = [])),
    request_body = ProgressReport,
    responses((status = 200, body = UserDataDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn progress(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<ProgressReport>,
) -> AppResult<Json<UserDataDto>> {
    let stopped = matches!(req.event, watch::ProgressEvent::Stop);
    crate::services::stream_limit::report(&state, auth.user_id, auth.device_id, stopped).await?;
    Ok(Json(watch::report(&state, auth.user_id, &req).await?))
}

/// Manual mark as watched (for a series and season all episodes).
#[utoipa::path(
    post,
    path = "/items/{id}/watched",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn mark_watched(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    watch::set_watched(&state, auth.user_id, id, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes the watched mark.
#[utoipa::path(
    delete,
    path = "/items/{id}/watched",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 404, body = Problem))
)]
pub async fn unmark_watched(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    watch::set_watched(&state, auth.user_id, id, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PreferredVersionInput {
    /// Item version, `null` = back to automatic selection by device.
    pub media_file_id: Option<Uuid>,
}

/// Remembers the version that "Play" should start. For an episode it applies to the whole series
/// (by version label, e.g. "1080p"). If the device cannot play it, one is chosen automatically.
#[utoipa::path(
    put,
    path = "/items/{id}/preferred-version",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = PreferredVersionInput,
    responses((status = 204), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn set_preferred_version(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(input): Json<PreferredVersionInput>,
) -> AppResult<StatusCode> {
    crate::routes::items::require_visible(&state, &auth, id).await?;
    let item = load(&state, id).await?;
    watch::set_preferred_version(&state, auth.user_id, &item, input.media_file_id).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HomeDto {
    /// Block format version.
    pub version: u32,
    /// Blocks in display order: `{ id, type: row | banner | notice, ... }`.
    /// The client silently skips an unknown type.
    #[schema(value_type = Vec<HashMap<String, serde_json::Value>>)]
    pub blocks: Vec<Value>,
    /// Summaries of items the blocks refer to (the client does not need to call the detail).
    pub items: HashMap<Uuid, ItemSummaryDto>,
}

/// Home screen: built-in rows (continue, next episode, recently added) and blocks
/// from extensions. An extension failure omits only its blocks.
#[utoipa::path(
    get,
    path = "/home",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = HomeDto))
)]
pub async fn home(State(state): State<AppState>, auth: AuthUser) -> AppResult<Json<HomeDto>> {
    let ctx = auth.ctx(&state).await?;
    // the user's own layout: order and hidden rows
    let layout = home::layout(&state, auth.user_id).await?;
    let blocks: Vec<_> = home::arrange(home::blocks(&state, &ctx).await, &layout)
        .into_iter()
        .filter(|b| !home::is_hidden(&layout, &b.id))
        .collect();
    // built-in and plugin rows: only titles visible to the user's role
    let ids = kinovna_db::visibility::visible_ids(
        state.db(),
        &home::referenced_items(&blocks),
        &auth.content,
    )
    .await?;
    let rows = items::get_many(state.db(), &ids).await?;
    let items: HashMap<Uuid, ItemSummaryDto> = summaries(&state, rows, auth.user_id)
        .await?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let known = items.keys().copied().collect();
    let blocks = home::retain_known(blocks, &known);
    Ok(Json(HomeDto {
        version: UI_VERSION,
        blocks: blocks
            .into_iter()
            .map(|b| serde_json::to_value(b).expect("block serializes"))
            .collect(),
        items,
    }))
}

/// Home page block in the layout settings.
#[derive(Debug, Serialize, ToSchema)]
pub struct HomeLayoutBlockDto {
    pub id: String,
    /// Block heading (`null` for blocks without a heading, e.g. notices).
    pub title: Option<String>,
    pub hidden: bool,
}

/// Home page blocks of the user in their order, including hidden ones. Blocks without content (e.g.
/// an empty "Continue watching") are not here, they appear once they have something to show.
#[utoipa::path(
    get,
    path = "/me/home-layout",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<HomeLayoutBlockDto>))
)]
pub async fn home_layout(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<Vec<HomeLayoutBlockDto>>> {
    let ctx = auth.ctx(&state).await?;
    let layout = home::layout(&state, auth.user_id).await?;
    Ok(Json(
        home::arrange(home::blocks(&state, &ctx).await, &layout)
            .iter()
            .map(|b| HomeLayoutBlockDto {
                id: b.id.clone(),
                title: home::block_title(b),
                hidden: home::is_hidden(&layout, &b.id),
            })
            .collect(),
    ))
}

/// Saves the custom home page layout (order and hidden blocks by `id`).
/// Empty layout = default state.
#[utoipa::path(
    put,
    path = "/me/home-layout",
    tag = TAG,
    security(("bearer" = [])),
    request_body = HomeLayout,
    responses((status = 204), (status = 422, body = Problem))
)]
pub async fn set_home_layout(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(layout): Json<HomeLayout>,
) -> AppResult<StatusCode> {
    home::save_layout(&state, auth.user_id, &layout).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- item actions from extensions ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct ItemActionDto {
    /// Extension that offers the action.
    pub provider: String,
    pub id: String,
    pub label: String,
    /// Icon name (the client maps it to its own set).
    pub icon: Option<String>,
    /// JSON schema of the input (the client generates a form), `null` = no input.
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub input_schema: Option<Value>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ActionResultDto {
    pub message: Option<String>,
    /// The client should reload the item detail.
    pub refresh: bool,
}

async fn load(state: &AppState, id: Uuid) -> AppResult<ItemRow> {
    items::get(state.db(), id).await?.ok_or(AppError::NotFound)
}

/// Actions that extensions offer on an item (e.g. "Find subtitles").
#[utoipa::path(
    get,
    path = "/items/{id}/actions",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<ItemActionDto>), (status = 404, body = Problem))
)]
pub async fn item_actions(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<ItemActionDto>>> {
    let item = item_ref(&state, &load(&state, id).await?).await?;
    let ctx = auth.ctx(&state).await?;
    let mut out = Vec::new();
    for provider in state
        .extensions()
        .item_action_providers_where(|plugin| auth.can(&plugin_use(plugin)))
    {
        // an unavailable extension only omits its actions
        match with_timeout(
            kinovna_extensions::DEFAULT_CALL_TIMEOUT,
            provider.actions(&ctx, &item),
        )
        .await
        {
            Ok(actions) => out.extend(actions.into_iter().map(|a| ItemActionDto {
                provider: provider.id().to_owned(),
                id: a.id,
                label: a.label,
                icon: a.icon,
                input_schema: a.input_schema.map(|s| s.0),
            })),
            Err(err) => {
                tracing::warn!(provider = provider.id(), error = %err, "item actions failed")
            }
        }
    }
    Ok(Json(out))
}

/// Runs an extension action (body = input per `input_schema`).
#[utoipa::path(
    post,
    path = "/items/{id}/actions/{action_id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), ("action_id" = String, Path)),
    request_body(content = Object, description = "Input object matching the action's `input_schema`"),
    responses((status = 200, body = ActionResultDto), (status = 404, body = Problem), (status = 503, body = Problem))
)]
pub async fn invoke_action(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((id, action_id)): Path<(Uuid, String)>,
    body: Option<Json<Value>>,
) -> AppResult<Json<ActionResultDto>> {
    let item = item_ref(&state, &load(&state, id).await?).await?;
    let ctx = auth.ctx(&state).await?;
    let input = body.map(|Json(v)| v).unwrap_or(Value::Null);
    for provider in state
        .extensions()
        .item_action_providers_where(|plugin| auth.can(&plugin_use(plugin)))
    {
        let offered = with_timeout(
            kinovna_extensions::DEFAULT_CALL_TIMEOUT,
            provider.actions(&ctx, &item),
        )
        .await
        .unwrap_or_default();
        if !offered.iter().any(|a| a.id == action_id) {
            continue;
        }
        let result = with_timeout(
            kinovna_extensions::DEFAULT_CALL_TIMEOUT,
            provider.invoke(&ctx, &action_id, &item, input),
        )
        .await
        .map_err(|e| AppError::Unavailable(e.to_string()))?;
        return Ok(Json(ActionResultDto {
            message: result.message,
            refresh: result.refresh,
        }));
    }
    Err(AppError::NotFound)
}

// ---------- actions on version tracks (`capabilities.track_actions`) ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct TrackActionDto {
    /// Extension that offers the action.
    pub provider: String,
    pub id: String,
    pub label: String,
    pub icon: Option<String>,
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub input_schema: Option<Value>,
    /// Track kinds the action applies to (`subtitle`, `audio`).
    pub kinds: Vec<String>,
    /// Only text subtitles.
    pub text_only: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct TrackActionRequest {
    /// Version (file) of the item.
    pub file_id: Uuid,
    /// `emb_<file>_<index>` or `ext_<id>`.
    pub track_ref: String,
    /// Input per the action's `input_schema`.
    #[serde(default)]
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub input: Option<Value>,
}

/// Actions that extensions offer on the tracks of the item's versions (e.g. "Translate subtitles").
#[utoipa::path(
    get,
    path = "/items/{id}/track-actions",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<TrackActionDto>), (status = 404, body = Problem))
)]
pub async fn track_actions(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<TrackActionDto>>> {
    let item = item_ref(&state, &load(&state, id).await?).await?;
    let ctx = auth.ctx(&state).await?;
    let mut out = Vec::new();
    for provider in state
        .extensions()
        .item_action_providers_where(|plugin| auth.can(&plugin_use(plugin)))
    {
        match with_timeout(
            kinovna_extensions::DEFAULT_CALL_TIMEOUT,
            provider.track_actions(&ctx, &item),
        )
        .await
        {
            Ok(actions) => out.extend(actions.into_iter().map(|a| TrackActionDto {
                provider: provider.id().to_owned(),
                id: a.action.id,
                label: a.action.label,
                icon: a.action.icon,
                input_schema: a.action.input_schema.map(|s| s.0),
                kinds: a.kinds,
                text_only: a.text_only,
            })),
            Err(err) => {
                tracing::warn!(provider = provider.id(), error = %err, "track actions failed")
            }
        }
    }
    Ok(Json(out))
}

/// The track of a version of the item (embedded stream or external track).
async fn track_target(
    state: &AppState,
    item_id: Uuid,
    req: &TrackActionRequest,
) -> AppResult<TrackTarget> {
    use crate::services::subtitles::TrackRef;
    use crate::services::subtitles::is_text_codec;
    use kinovna_db::files as db_files;

    let file = db_files::file(state.db(), req.file_id)
        .await?
        .filter(|f| f.media_item_id == item_id)
        .ok_or(AppError::NotFound)?;
    let track = TrackRef::parse(&req.track_ref).ok_or(AppError::NotFound)?;
    let (kind, external, language, codec, title, forced, sdh) = match track {
        TrackRef::Embedded { file_id, index } if file_id == file.id => {
            let s = db_files::streams_of_files(state.db(), &[file.id])
                .await?
                .into_iter()
                .find(|s| s.stream_index == index && s.kind != "video")
                .ok_or(AppError::NotFound)?;
            (
                s.kind,
                false,
                s.language,
                s.codec,
                s.title,
                s.is_forced,
                s.is_sdh,
            )
        }
        TrackRef::External(track_id) => {
            let t = db_files::external_track(state.db(), track_id)
                .await?
                .filter(|t| t.media_file_id == file.id)
                .ok_or(AppError::NotFound)?;
            (
                t.kind,
                true,
                t.language,
                t.codec,
                t.title,
                t.is_forced,
                false,
            )
        }
        TrackRef::Embedded { .. } => return Err(AppError::NotFound),
    };
    Ok(TrackTarget {
        file_id: file.id,
        track_ref: track.to_string(),
        text: kind == "subtitle" && is_text_codec(&codec),
        kind,
        external,
        language,
        codec,
        title,
        forced,
        sdh,
        root_id: file.root_id,
        rel_path: file.rel_path,
    })
}

/// Runs an extension action on a track (body = the version, the track and the input).
#[utoipa::path(
    post,
    path = "/items/{id}/track-actions/{provider}/{action_id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), ("provider" = String, Path), ("action_id" = String, Path)),
    request_body = TrackActionRequest,
    responses((status = 200, body = ActionResultDto), (status = 404, body = Problem), (status = 503, body = Problem))
)]
pub async fn invoke_track_action(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((id, provider_id, action_id)): Path<(Uuid, String, String)>,
    Json(req): Json<TrackActionRequest>,
) -> AppResult<Json<ActionResultDto>> {
    let item = item_ref(&state, &load(&state, id).await?).await?;
    let ctx = auth.ctx(&state).await?;
    let track = track_target(&state, id, &req).await?;
    let provider = state
        .extensions()
        .item_action_providers_where(|plugin| auth.can(&plugin_use(plugin)))
        .into_iter()
        .find(|p| p.id() == provider_id)
        .ok_or(AppError::NotFound)?;
    let offered = with_timeout(
        kinovna_extensions::DEFAULT_CALL_TIMEOUT,
        provider.track_actions(&ctx, &item),
    )
    .await
    .unwrap_or_default();
    let action = offered
        .iter()
        .find(|a| a.action.id == action_id)
        .ok_or(AppError::NotFound)?;
    if !action.kinds.contains(&track.kind) || (action.text_only && !track.text) {
        return Err(AppError::BadRequest(
            "the action does not apply to this track".into(),
        ));
    }
    let result = with_timeout(
        kinovna_extensions::DEFAULT_CALL_TIMEOUT,
        provider.invoke_track(
            &ctx,
            &action_id,
            &item,
            &track,
            req.input.unwrap_or(Value::Null),
        ),
    )
    .await
    .map_err(|e| AppError::Unavailable(e.to_string()))?;
    Ok(Json(ActionResultDto {
        message: result.message,
        refresh: result.refresh,
    }))
}
