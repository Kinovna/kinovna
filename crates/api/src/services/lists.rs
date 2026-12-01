//! User lists: favorites and "want to watch" (created automatically, one of each kind) and custom
//! lists (private, shared with selected users – read-only or editable – or with everyone). Changes emit events, so
//! extensions can synchronize them with their service; changes made on behalf of an extension are not returned to it.

use kinovna_db::lists::{self as db, ListRow};
use kinovna_db::{items, users};
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::lists::{ListInfo, ListKind, ListSpec, ListsHost};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

pub const MAX_NAME: usize = 200;

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ListDto {
    pub id: Uuid,
    /// `favorites`, `watchlist`, `custom`
    pub kind: String,
    /// Empty for favorites and "want to watch" (the client shows a translated name).
    pub name: String,
    pub description: String,
    /// `private`, `shared` (visible to all server users) or `shared_edit` (everyone may
    /// edit items).
    pub visibility: String,
    /// A list of the signed-in user (they can rename, share and delete it).
    pub own: bool,
    /// May the signed-in user add, remove and reorder items (the owner or sharing for editing).
    pub can_edit: bool,
    /// How many users the list is shared with (only for custom lists, otherwise 0).
    pub share_count: i64,
    pub owner: String,
    /// Extension the list is synchronized with (e.g. `histra`).
    pub source: Option<String>,
    pub item_count: i64,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
}

/// What the user may do with a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Owner: everything.
    Owner,
    /// Shared for editing: items and their order.
    Edit,
    /// Read-only (shared read-only or with everyone).
    View,
}

impl Access {
    pub fn can_edit(self) -> bool {
        self != Access::View
    }

    /// Access of another user: personal sharing (`Some(can_edit)`) and sharing with everyone.
    fn of(personal: Option<bool>, visibility: &str) -> Option<Access> {
        if personal == Some(true) || visibility == "shared_edit" {
            Some(Access::Edit)
        } else if personal.is_some() || visibility == "shared" {
            Some(Access::View)
        } else {
            None
        }
    }
}

pub fn dto(row: ListRow, access: Access, owner: String) -> ListDto {
    let own = access == Access::Owner;
    ListDto {
        own,
        can_edit: access.can_edit(),
        share_count: if own { row.share_count } else { 0 },
        name: if row.kind == "custom" {
            row.name
        } else {
            String::new()
        },
        id: row.id,
        kind: row.kind,
        description: row.description,
        visibility: row.visibility,
        owner,
        source: row.source,
        item_count: row.item_count,
        updated_at: row.updated_at,
    }
}

fn kind(row: &ListRow) -> ListKind {
    ListKind::parse(&row.kind).unwrap_or(ListKind::Custom)
}

fn publish(state: &AppState, origin: Option<&str>, user_id: Uuid, payload: EventPayload) {
    match origin {
        Some(origin) => state.events().publish_from(origin, Some(user_id), payload),
        None => state.events().publish(Some(user_id), payload),
    }
}

fn new_row(user_id: Uuid, kind: ListKind, name: &str, description: &str) -> ListRow {
    let now = OffsetDateTime::now_utc();
    ListRow {
        id: Uuid::now_v7(),
        user_id,
        kind: kind.as_str().into(),
        name: name.into(),
        description: description.into(),
        visibility: "private".into(),
        source: None,
        external_id: None,
        created_at: now,
        updated_at: now,
        item_count: 0,
        share_count: 0,
    }
}

/// Favorites or "want to watch" of the user (created on first use).
pub async fn system_list(state: &AppState, user_id: Uuid, kind: ListKind) -> AppResult<ListRow> {
    if let Some(row) = db::system(state.db(), user_id, kind.as_str()).await? {
        return Ok(row);
    }
    let row = new_row(user_id, kind, kind.as_str(), "");
    db::insert(state.db(), &row).await?;
    Ok(row)
}

/// Lists visible to the user (own including system ones, then those shared by others).
pub async fn visible(state: &AppState, user_id: Uuid) -> AppResult<Vec<ListDto>> {
    system_list(state, user_id, ListKind::Favorites).await?;
    system_list(state, user_id, ListKind::Watchlist).await?;
    let rows = db::visible_to(state.db(), user_id).await?;
    let shared: std::collections::HashMap<Uuid, bool> = db::shared_with(state.db(), user_id)
        .await?
        .into_iter()
        .collect();
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let access = if row.user_id == user_id {
            Access::Owner
        } else {
            Access::of(shared.get(&row.id).copied(), &row.visibility).unwrap_or(Access::View)
        };
        let owner = owner_name(state, row.user_id).await?;
        out.push(dto(row, access, owner));
    }
    Ok(out)
}

pub async fn owner_name(state: &AppState, user_id: Uuid) -> AppResult<String> {
    Ok(users::get(state.db(), user_id)
        .await?
        .map(|u| u.username)
        .unwrap_or_default())
}

/// A list and the user's access to it; an inaccessible list is 404.
pub async fn access(
    state: &AppState,
    user_id: Uuid,
    list_id: Uuid,
) -> AppResult<(ListRow, Access)> {
    let row = db::get(state.db(), list_id)
        .await?
        .ok_or(AppError::NotFound)?;
    if row.user_id == user_id {
        return Ok((row, Access::Owner));
    }
    let personal = db::share_of(state.db(), list_id, user_id).await?;
    match Access::of(personal, &row.visibility) {
        Some(access) => Ok((row, access)),
        None => Err(AppError::NotFound),
    }
}

/// List for editing (owner only).
async fn writable(state: &AppState, user_id: Uuid, list_id: Uuid) -> AppResult<ListRow> {
    match access(state, user_id, list_id).await? {
        (row, Access::Owner) => Ok(row),
        _ => Err(AppError::Forbidden),
    }
}

/// List for item changes (the owner or sharing for editing).
async fn items_writable(state: &AppState, user_id: Uuid, list_id: Uuid) -> AppResult<ListRow> {
    match access(state, user_id, list_id).await? {
        (row, a) if a.can_edit() => Ok(row),
        _ => Err(AppError::Forbidden),
    }
}

fn validate_name(name: &str) -> AppResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME {
        return Err(AppError::field("name", "use 1–200 characters"));
    }
    Ok(name.to_owned())
}

fn validate_visibility(v: &str) -> AppResult<()> {
    if matches!(v, "private" | "shared" | "shared_edit") {
        Ok(())
    } else {
        Err(AppError::field(
            "visibility",
            "use private, shared or shared_edit",
        ))
    }
}

/// New custom list.
pub async fn create(
    state: &AppState,
    origin: Option<&str>,
    user_id: Uuid,
    name: &str,
    description: &str,
    visibility: &str,
) -> AppResult<ListRow> {
    validate_visibility(visibility)?;
    let mut row = new_row(
        user_id,
        ListKind::Custom,
        &validate_name(name)?,
        description.trim(),
    );
    row.visibility = visibility.into();
    db::insert(state.db(), &row).await?;
    publish(
        state,
        origin,
        user_id,
        EventPayload::ListCreated {
            list_id: row.id,
            list_kind: ListKind::Custom,
        },
    );
    Ok(row)
}

/// Change of name, description or visibility (for system lists only visibility).
pub async fn update(
    state: &AppState,
    user_id: Uuid,
    list_id: Uuid,
    name: Option<&str>,
    description: Option<&str>,
    visibility: Option<&str>,
) -> AppResult<ListRow> {
    let mut row = writable(state, user_id, list_id).await?;
    if row.kind == "custom" {
        if let Some(name) = name {
            row.name = validate_name(name)?;
        }
        if let Some(d) = description {
            row.description = d.trim().to_owned();
        }
    }
    if let Some(v) = visibility {
        validate_visibility(v)?;
        row.visibility = v.to_owned();
    }
    row.updated_at = OffsetDateTime::now_utc();
    db::update(state.db(), &row).await?;
    publish(
        state,
        None,
        user_id,
        EventPayload::ListUpdated {
            list_id,
            list_kind: kind(&row),
        },
    );
    Ok(row)
}

/// Deleting a custom list (favorites and "want to watch" cannot be deleted).
pub async fn delete(state: &AppState, user_id: Uuid, list_id: Uuid) -> AppResult<()> {
    let row = writable(state, user_id, list_id).await?;
    if row.kind != "custom" {
        return Err(AppError::Conflict(
            "favorites and watchlist cannot be deleted".into(),
        ));
    }
    db::delete(state.db(), list_id).await?;
    publish(
        state,
        None,
        user_id,
        EventPayload::ListDeleted {
            list_id,
            list_kind: ListKind::Custom,
            source: row.source,
            external_id: row.external_id,
        },
    );
    Ok(())
}

/// Adding or removing an item (owner or sharing for editing). The event belongs to the owner
/// of the list (the extension synchronizes it for the owner).
pub async fn set_item(
    state: &AppState,
    origin: Option<&str>,
    user_id: Uuid,
    list_id: Uuid,
    item_id: Uuid,
    present: bool,
) -> AppResult<()> {
    let row = items_writable(state, user_id, list_id).await?;
    items::get(state.db(), item_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let changed = if present {
        db::add(state.db(), list_id, item_id, OffsetDateTime::now_utc()).await?
    } else {
        db::remove(state.db(), list_id, item_id).await?
    };
    if changed {
        let list_kind = kind(&row);
        let payload = if present {
            EventPayload::ListItemAdded {
                list_id,
                list_kind,
                item_id,
            }
        } else {
            EventPayload::ListItemRemoved {
                list_id,
                list_kind,
                item_id,
            }
        };
        publish(state, origin, row.user_id, payload);
    }
    Ok(())
}

/// Favorites / "want to watch" for an item (heart, bookmark).
pub async fn set_system(
    state: &AppState,
    user_id: Uuid,
    item_id: Uuid,
    kind: ListKind,
    present: bool,
) -> AppResult<()> {
    let list = system_list(state, user_id, kind).await?;
    set_item(state, None, user_id, list.id, item_id, present).await
}

/// Order of items of a custom list.
pub async fn reorder(
    state: &AppState,
    user_id: Uuid,
    list_id: Uuid,
    order: &[Uuid],
) -> AppResult<()> {
    let row = items_writable(state, user_id, list_id).await?;
    db::reorder(state.db(), list_id, order).await?;
    publish(
        state,
        None,
        row.user_id,
        EventPayload::ListUpdated {
            list_id,
            list_kind: kind(&row),
        },
    );
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ListShareDto {
    pub user_id: Uuid,
    /// User name (ignored on save).
    #[serde(default)]
    pub username: String,
    /// May add, remove and reorder items.
    #[serde(default)]
    pub can_edit: bool,
}

/// Who a custom list is shared with (owner only).
pub async fn shares(
    state: &AppState,
    user_id: Uuid,
    list_id: Uuid,
) -> AppResult<Vec<ListShareDto>> {
    writable(state, user_id, list_id).await?;
    Ok(db::shares(state.db(), list_id)
        .await?
        .into_iter()
        .map(|(user_id, username, can_edit)| ListShareDto {
            user_id,
            username,
            can_edit,
        })
        .collect())
}

/// Sets sharing of a custom list with users (replaces the existing) and possibly with everyone
/// (`everyone` = visibility); owner only.
pub async fn set_shares(
    state: &AppState,
    user_id: Uuid,
    list_id: Uuid,
    shares: &[ListShareDto],
    everyone: Option<&str>,
) -> AppResult<()> {
    let mut row = writable(state, user_id, list_id).await?;
    if row.kind != "custom" {
        return Err(AppError::Conflict(
            "favorites and watchlist cannot be shared with users".into(),
        ));
    }
    let mut out: Vec<(Uuid, bool)> = Vec::with_capacity(shares.len());
    for share in shares {
        if share.user_id == user_id {
            return Err(AppError::field("shares", "the list is already yours"));
        }
        if users::get(state.db(), share.user_id).await?.is_none() {
            return Err(AppError::field("shares", "unknown user"));
        }
        match out.iter_mut().find(|(id, _)| *id == share.user_id) {
            Some(existing) => existing.1 = share.can_edit,
            None => out.push((share.user_id, share.can_edit)),
        }
    }
    let now = OffsetDateTime::now_utc();
    if let Some(v) = everyone {
        validate_visibility(v)?;
        row.visibility = v.to_owned();
        row.updated_at = now;
        db::update(state.db(), &row).await?;
    }
    db::set_shares(state.db(), list_id, &out, now).await?;
    publish(
        state,
        None,
        user_id,
        EventPayload::ListUpdated {
            list_id,
            list_kind: ListKind::Custom,
        },
    );
    Ok(())
}

/// May the user see the list (for live events of shared lists)?
pub async fn can_read(state: &AppState, user_id: Uuid, list_id: Uuid) -> bool {
    access(state, user_id, list_id).await.is_ok()
}

// ---------- for extensions ----------

fn info(row: ListRow) -> ListInfo {
    ListInfo {
        kind: kind(&row),
        id: row.id,
        user_id: row.user_id,
        name: row.name,
        description: row.description,
        source: row.source,
        external_id: row.external_id,
        item_count: row.item_count.max(0) as u64,
    }
}

fn ext(err: AppError) -> ExtError {
    match err {
        AppError::NotFound => ExtError::NotFound,
        other => ExtError::Invalid(other.to_string()),
    }
}

/// Lists for extensions (reads and changes on behalf of the extension).
pub struct HostLists(pub AppState);

impl HostLists {
    async fn owner_of(&self, list_id: Uuid) -> ExtResult<Uuid> {
        Ok(db::get(self.0.db(), list_id)
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?
            .ok_or(ExtError::NotFound)?
            .user_id)
    }
}

#[async_trait]
impl ListsHost for HostLists {
    async fn lists(&self, user_id: Uuid) -> ExtResult<Vec<ListInfo>> {
        system_list(&self.0, user_id, ListKind::Favorites)
            .await
            .map_err(ext)?;
        system_list(&self.0, user_id, ListKind::Watchlist)
            .await
            .map_err(ext)?;
        Ok(db::of_user(self.0.db(), user_id)
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?
            .into_iter()
            .map(info)
            .collect())
    }

    async fn list_items(&self, list_id: Uuid) -> ExtResult<Vec<Uuid>> {
        Ok(db::items(self.0.db(), list_id)
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    async fn ensure_list(
        &self,
        origin: &str,
        user_id: Uuid,
        spec: ListSpec,
    ) -> ExtResult<ListInfo> {
        let state = &self.0;
        let mut row = match spec.kind {
            ListKind::Custom => {
                let existing = db::of_user(state.db(), user_id)
                    .await
                    .map_err(|e| ExtError::Other(e.to_string()))?
                    .into_iter()
                    .find(|l| {
                        l.kind == "custom"
                            && l.source.as_deref() == Some(origin)
                            && l.external_id.is_some()
                            && l.external_id == spec.external_id
                    });
                match existing {
                    Some(row) => row,
                    None => create(
                        state,
                        Some(origin),
                        user_id,
                        &spec.name,
                        &spec.description,
                        "private",
                    )
                    .await
                    .map_err(ext)?,
                }
            }
            kind => system_list(state, user_id, kind).await.map_err(ext)?,
        };
        if spec.external_id.is_some()
            && (row.source.as_deref() != Some(origin) || row.external_id != spec.external_id)
        {
            row.source = Some(origin.to_owned());
            row.external_id = spec.external_id;
            row.updated_at = OffsetDateTime::now_utc();
            db::update(state.db(), &row)
                .await
                .map_err(|e| ExtError::Other(e.to_string()))?;
        }
        Ok(info(row))
    }

    async fn link_list(
        &self,
        origin: &str,
        list_id: Uuid,
        external_id: Option<&str>,
    ) -> ExtResult<()> {
        let state = &self.0;
        let mut row = db::get(state.db(), list_id)
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?
            .ok_or(ExtError::NotFound)?;
        row.source = external_id.map(|_| origin.to_owned());
        row.external_id = external_id.map(str::to_owned);
        row.updated_at = OffsetDateTime::now_utc();
        db::update(state.db(), &row)
            .await
            .map_err(|e| ExtError::Other(e.to_string()))
    }

    async fn add_to_list(&self, origin: &str, list_id: Uuid, item_id: Uuid) -> ExtResult<()> {
        let owner = self.owner_of(list_id).await?;
        set_item(&self.0, Some(origin), owner, list_id, item_id, true)
            .await
            .map_err(ext)
    }

    async fn remove_from_list(&self, origin: &str, list_id: Uuid, item_id: Uuid) -> ExtResult<()> {
        let owner = self.owner_of(list_id).await?;
        set_item(&self.0, Some(origin), owner, list_id, item_id, false)
            .await
            .map_err(ext)
    }
}
