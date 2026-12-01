//! User lists: favorites, "want to watch" and custom lists (private and shared).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use kinovna_db::{items, lists as db};
use kinovna_domain::permissions::keys;
use kinovna_extensions::lists::ListKind;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::routes::items::{ItemSummaryDto, summaries};
use crate::services::lists::{self as svc, ListDto, ListShareDto};
use crate::state::AppState;

pub const TAG: &str = "lists";

/// Lists of the signed-in user (favorites, want to watch, custom) and other people's shared lists.
#[utoipa::path(
    get,
    path = "/me/lists",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<ListDto>))
)]
pub async fn my_lists(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<Vec<ListDto>>> {
    Ok(Json(svc::visible(&state, auth.user_id).await?))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateList {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// `private` (default) or `shared`.
    pub visibility: Option<String>,
}

/// Sharing (with users or with everyone) only with the `lists.share` permission; unsharing is always allowed.
fn require_share(auth: &AuthUser, sharing: bool) -> AppResult<()> {
    if sharing && !auth.can(keys::LISTS_SHARE) {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

fn shares_visibility(visibility: Option<&str>) -> bool {
    visibility.is_some_and(|v| v != "private")
}

async fn list_dto(state: &AppState, list_id: Uuid, user_id: Uuid) -> AppResult<ListDto> {
    let (row, access) = svc::access(state, user_id, list_id).await?;
    let owner = svc::owner_name(state, row.user_id).await?;
    Ok(svc::dto(row, access, owner))
}

/// New custom list.
#[utoipa::path(
    post,
    path = "/me/lists",
    tag = TAG,
    security(("bearer" = [])),
    request_body = CreateList,
    responses((status = 201, body = ListDto), (status = 422, body = Problem))
)]
pub async fn create_list(
    State(state): State<AppState>,
    auth: AuthUser,
    Json(req): Json<CreateList>,
) -> AppResult<(StatusCode, Json<ListDto>)> {
    if !auth.can(keys::LISTS_CREATE) {
        return Err(AppError::Forbidden);
    }
    require_share(&auth, shares_visibility(req.visibility.as_deref()))?;
    let row = svc::create(
        &state,
        None,
        auth.user_id,
        &req.name,
        &req.description,
        req.visibility.as_deref().unwrap_or("private"),
    )
    .await?;
    Ok((
        StatusCode::CREATED,
        Json(list_dto(&state, row.id, auth.user_id).await?),
    ))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ListDetailDto {
    pub list: ListDto,
    /// Items in list order.
    pub items: Vec<ItemSummaryDto>,
}

/// List with items (own or shared).
#[utoipa::path(
    get,
    path = "/lists/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = ListDetailDto), (status = 404, body = Problem))
)]
pub async fn list_detail(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ListDetailDto>> {
    let list = list_dto(&state, id, auth.user_id).await?;
    let order: Vec<Uuid> = db::items(state.db(), id)
        .await?
        .into_iter()
        .map(|(i, _)| i)
        .collect();
    let order = kinovna_db::visibility::visible_ids(state.db(), &order, &auth.content).await?;
    let rows = items::get_many(state.db(), &order).await?;
    let mut by_id: HashMap<Uuid, ItemSummaryDto> = summaries(&state, rows, auth.user_id)
        .await?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let items = order.iter().filter_map(|id| by_id.remove(id)).collect();
    Ok(Json(ListDetailDto { list, items }))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateList {
    pub name: Option<String>,
    pub description: Option<String>,
    pub visibility: Option<String>,
}

/// List edit (owner only; for favorites and "want to watch" only the visibility).
#[utoipa::path(
    patch,
    path = "/lists/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateList,
    responses((status = 200, body = ListDto), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn update_list(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateList>,
) -> AppResult<Json<ListDto>> {
    require_share(&auth, shares_visibility(req.visibility.as_deref()))?;
    svc::update(
        &state,
        auth.user_id,
        id,
        req.name.as_deref(),
        req.description.as_deref(),
        req.visibility.as_deref(),
    )
    .await?;
    Ok(Json(list_dto(&state, id, auth.user_id).await?))
}

/// Deletes a custom list.
#[utoipa::path(
    delete,
    path = "/lists/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem))
)]
pub async fn delete_list(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<StatusCode> {
    svc::delete(&state, auth.user_id, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Adds an item to a list.
#[utoipa::path(
    put,
    path = "/lists/{id}/items/{item_id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), ("item_id" = Uuid, Path)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn add_list_item(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((id, item_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    svc::set_item(&state, None, auth.user_id, id, item_id, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes an item from a list.
#[utoipa::path(
    delete,
    path = "/lists/{id}/items/{item_id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), ("item_id" = Uuid, Path)),
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn remove_list_item(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((id, item_id)): Path<(Uuid, Uuid)>,
) -> AppResult<StatusCode> {
    svc::set_item(&state, None, auth.user_id, id, item_id, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ListOrder {
    /// Items in the new order.
    pub items: Vec<Uuid>,
}

/// New item order.
#[utoipa::path(
    put,
    path = "/lists/{id}/order",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = ListOrder,
    responses((status = 204), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn reorder_list(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<ListOrder>,
) -> AppResult<StatusCode> {
    svc::reorder(&state, auth.user_id, id, &req.items).await?;
    Ok(StatusCode::NO_CONTENT)
}

macro_rules! system_toggle {
    ($add:ident, $remove:ident, $path:literal, $kind:expr, $what:literal) => {
        #[doc = concat!("Add to: ", $what, ".")]
        #[utoipa::path(
                                    put,
                                    path = $path,
                                    tag = TAG,
                                    security(("bearer" = [])),
                                    params(("id" = Uuid, Path)),
                                    responses((status = 204), (status = 404, body = Problem))
                                )]
        pub async fn $add(
            State(state): State<AppState>,
            auth: AuthUser,
            Path(id): Path<Uuid>,
        ) -> AppResult<StatusCode> {
            svc::set_system(&state, auth.user_id, id, $kind, true).await?;
            Ok(StatusCode::NO_CONTENT)
        }

        #[doc = concat!("Remove from: ", $what, ".")]
        #[utoipa::path(
                                    delete,
                                    path = $path,
                                    tag = TAG,
                                    security(("bearer" = [])),
                                    params(("id" = Uuid, Path)),
                                    responses((status = 204), (status = 404, body = Problem))
                                )]
        pub async fn $remove(
            State(state): State<AppState>,
            auth: AuthUser,
            Path(id): Path<Uuid>,
        ) -> AppResult<StatusCode> {
            svc::set_system(&state, auth.user_id, id, $kind, false).await?;
            Ok(StatusCode::NO_CONTENT)
        }
    };
}

system_toggle!(
    add_favorite,
    remove_favorite,
    "/items/{id}/favorite",
    ListKind::Favorites,
    "favorites"
);
system_toggle!(
    add_watchlist,
    remove_watchlist,
    "/items/{id}/watchlist",
    ListKind::Watchlist,
    "watchlist"
);

/// Who the list is shared with (owner only).
#[utoipa::path(
    get,
    path = "/lists/{id}/shares",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<ListShareDto>), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn list_shares(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<ListShareDto>>> {
    Ok(Json(svc::shares(&state, auth.user_id, id).await?))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateShares {
    /// Full sharing list (sharing with others is revoked).
    pub shares: Vec<ListShareDto>,
    /// Sharing with all users: `private`, `shared` (read) or `shared_edit` (edit);
    /// unchanged when omitted.
    pub everyone: Option<String>,
}

/// Sets sharing of a custom list with users (owner only).
#[utoipa::path(
    put,
    path = "/lists/{id}/shares",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateShares,
    responses(
        (status = 200, body = Vec<ListShareDto>),
        (status = 403, body = Problem),
        (status = 404, body = Problem),
        (status = 409, body = Problem),
        (status = 422, body = Problem)
    )
)]
pub async fn update_list_shares(
    State(state): State<AppState>,
    auth: AuthUser,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateShares>,
) -> AppResult<Json<Vec<ListShareDto>>> {
    require_share(
        &auth,
        !req.shares.is_empty() || shares_visibility(req.everyone.as_deref()),
    )?;
    svc::set_shares(
        &state,
        auth.user_id,
        id,
        &req.shares,
        req.everyone.as_deref(),
    )
    .await?;
    Ok(Json(svc::shares(&state, auth.user_id, id).await?))
}

#[derive(Debug, Serialize, ToSchema)]
pub struct UserRefDto {
    pub id: Uuid,
    pub username: String,
}

/// Other active users of the server (whom a list can be shared with).
#[utoipa::path(
    get,
    path = "/users",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<UserRefDto>))
)]
pub async fn share_users(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<Vec<UserRefDto>>> {
    let users = kinovna_db::users::list(state.db()).await?;
    let mut labels = crate::dto::user_labels(&users);
    Ok(Json(
        users
            .into_iter()
            .filter(|u| u.id != auth.user_id && !u.disabled)
            .map(|u| UserRefDto {
                id: u.id,
                username: labels.remove(&u.id).unwrap_or(u.username),
            })
            .collect(),
    ))
}
