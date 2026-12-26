//! Roles and permissions: the catalog (core + plugins), the signed-in user's permissions (from cache, a change
//! to a role or its permissions applies immediately) and role management by an administrator.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use kinovna_db::roles::{self as db, RoleRow};
use kinovna_db::visibility::{Location, Visibility};
use kinovna_domain::permissions::{
    ADMIN_ROLE, CORE, PermissionGroup, PermissionSet, USER_ROLE, validate_pattern,
};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult, FieldError};
use crate::state::AppState;

/// How long a stored user role is valid (changes via the API invalidate the cache immediately).
const USER_TTL: Duration = Duration::from_secs(60);

/// Role permissions and content restrictions.
#[derive(Debug, Clone)]
pub struct RoleRights {
    pub perms: Arc<PermissionSet>,
    pub content: Arc<Visibility>,
}

/// Role permissions by role key.
type RoleSets = Arc<HashMap<String, RoleRights>>;

/// Role, username, limits and when they were loaded.
#[derive(Clone)]
struct CachedUser {
    role: Arc<str>,
    name: Arc<str>,
    limits: UserLimits,
    at: Instant,
}

/// The user's own limits (`None` = the general one from the settings, 0 = unlimited), set on the account.
#[derive(Debug, Clone, Copy)]
pub struct UserLimits {
    /// The account the profile belongs to (the main user = themselves).
    pub account_id: Uuid,
    /// Library pages per minute; 0 = no request limits at all.
    pub list_rate: Option<u32>,
    /// Videos playing at once.
    pub max_streams: Option<u32>,
}

/// Role permissions and user roles in memory.
#[derive(Default)]
pub struct RoleCache {
    roles: RwLock<Option<RoleSets>>,
    /// Role and username (the name goes into the request record).
    users: Mutex<HashMap<Uuid, CachedUser>>,
}

impl RoleCache {
    /// After roles change (create, edit, delete).
    pub fn invalidate_roles(&self) {
        *self.roles.write().expect("role cache") = None;
    }

    /// After a user's role changes or the user is deleted.
    pub fn invalidate_user(&self, user_id: Uuid) {
        self.users.lock().expect("role cache").remove(&user_id);
    }
}

async fn role_sets(state: &AppState) -> AppResult<RoleSets> {
    if let Some(roles) = state.roles().roles.read().expect("role cache").clone() {
        return Ok(roles);
    }
    let roles: HashMap<String, RoleRights> = db::list(state.db())
        .await?
        .into_iter()
        .map(|r| {
            let perms = PermissionSet::new(r.permissions.0.clone());
            // an administrator always sees everything
            let content = if perms.is_all() {
                Visibility::all()
            } else {
                visibility(&r)
            };
            (
                r.key,
                RoleRights {
                    perms: Arc::new(perms),
                    content: Arc::new(content),
                },
            )
        })
        .collect();
    let roles = Arc::new(roles);
    *state.roles().roles.write().expect("role cache") = Some(Arc::clone(&roles));
    Ok(roles)
}

fn visibility(r: &RoleRow) -> Visibility {
    Visibility {
        locations: r.library_access.as_ref().map(|l| l.0.clone()),
        max_age: r.max_age,
        allow_unrated: r.allow_unrated,
        hidden_locks: None,
    }
}

/// Role and username (from the cache, otherwise from the database).
pub async fn identity(state: &AppState, user_id: Uuid) -> AppResult<Option<(Arc<str>, Arc<str>)>> {
    Ok(cached_user(state, user_id).await?.map(|u| (u.role, u.name)))
}

/// The user's own limits.
pub async fn limits(state: &AppState, user_id: Uuid) -> AppResult<UserLimits> {
    Ok(cached_user(state, user_id)
        .await?
        .ok_or(AppError::NotFound)?
        .limits)
}

async fn cached_user(state: &AppState, user_id: Uuid) -> AppResult<Option<CachedUser>> {
    let cached = state
        .roles()
        .users
        .lock()
        .expect("role cache")
        .get(&user_id)
        .filter(|u| u.at.elapsed() < USER_TTL)
        .cloned();
    if cached.is_some() {
        return Ok(cached);
    }
    let Some(row) = db::of_user(state.db(), user_id).await? else {
        return Ok(None);
    };
    let user = CachedUser {
        role: row.role.into(),
        name: row.username.into(),
        limits: UserLimits {
            account_id: row.account_id,
            list_rate: row.list_rate_limit.map(u32::from),
            max_streams: row.max_streams.map(u32::from),
        },
        at: Instant::now(),
    };
    state
        .roles()
        .users
        .lock()
        .expect("role cache")
        .insert(user_id, user.clone());
    Ok(Some(user))
}

/// Role and permissions of a user (`None` = the user does not exist).
pub async fn of_user(state: &AppState, user_id: Uuid) -> AppResult<Option<(Arc<str>, RoleRights)>> {
    let Some((role, _)) = identity(state, user_id).await? else {
        return Ok(None);
    };
    let sets = role_sets(state).await?;
    let rights = sets
        .get(role.as_ref())
        .cloned()
        .unwrap_or_else(|| RoleRights {
            perms: Arc::new(PermissionSet::default()),
            // unknown role: nothing
            content: Arc::new(Visibility {
                locations: Some(Vec::new()),
                max_age: None,
                allow_unrated: true,
                hidden_locks: None,
            }),
        });
    Ok(Some((role, rights)))
}

// ---------- catalog ----------

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PermissionDto {
    pub key: String,
    pub group: PermissionGroup,
    /// Plugin the permission belongs to (`null` for core permissions).
    pub plugin_id: Option<String>,
    pub plugin_name: Option<String>,
    /// For plugins a label from the plugin; core permissions are translated by the client by key.
    pub title: Option<String>,
    pub description: Option<String>,
}

/// All existing permissions: core and those of running plugins.
pub fn catalog(state: &AppState) -> Vec<PermissionDto> {
    let mut out: Vec<PermissionDto> = CORE
        .iter()
        .map(|(key, group)| PermissionDto {
            key: (*key).to_owned(),
            group: *group,
            plugin_id: None,
            plugin_name: None,
            title: None,
            description: None,
        })
        .collect();
    let mut plugins = state.extensions().plugin_permissions();
    plugins.sort_by(|a, b| (&a.plugin_name, &a.key).cmp(&(&b.plugin_name, &b.key)));
    out.extend(plugins.into_iter().map(|p| PermissionDto {
        key: p.key,
        group: PermissionGroup::Plugins,
        plugin_id: Some(p.plugin_id),
        plugin_name: Some(p.plugin_name),
        title: Some(p.title),
        description: Some(p.description),
    }));
    out
}

/// Specific permissions from the catalog that a set covers (for clients and plugins).
pub fn effective(state: &AppState, perms: &PermissionSet) -> Vec<String> {
    catalog(state)
        .into_iter()
        .filter(|p| perms.allows(&p.key))
        .map(|p| p.key)
        .collect()
}

// ---------- role management ----------

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RoleDto {
    pub key: String,
    pub name: String,
    pub description: String,
    /// Built-in role (`admin` cannot be changed, `user` cannot be deleted).
    pub builtin: bool,
    /// Permission patterns (`*` = everything, `plugin.*.use` = use all plugins).
    pub permissions: Vec<String>,
    /// Content restriction: only these roots or folders (`null` = the whole library).
    pub library_access: Option<Vec<LocationDto>>,
    /// Highest allowed age (`null` = unrestricted).
    pub max_age: Option<u8>,
    /// With an age restriction, also sees titles without a rating.
    pub allow_unrated: bool,
    pub user_count: i64,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
}

/// Allowed storage location: a root and a folder in it (`""` = the whole root).
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct LocationDto {
    pub root_id: Uuid,
    #[serde(default)]
    pub path: String,
}

impl From<RoleRow> for RoleDto {
    fn from(r: RoleRow) -> Self {
        Self {
            library_access: r.library_access.as_ref().map(|l| {
                l.0.iter()
                    .map(|x| LocationDto {
                        root_id: x.root_id,
                        path: x.path.clone(),
                    })
                    .collect()
            }),
            max_age: r.max_age,
            allow_unrated: r.allow_unrated,
            key: r.key,
            name: r.name,
            description: r.description,
            builtin: r.builtin,
            permissions: r.permissions.0,
            user_count: r.user_count,
            updated_at: r.updated_at,
        }
    }
}

pub async fn list(state: &AppState) -> AppResult<Vec<RoleDto>> {
    Ok(db::list(state.db())
        .await?
        .into_iter()
        .map(RoleDto::from)
        .collect())
}

pub async fn get(state: &AppState, key: &str) -> AppResult<RoleDto> {
    db::get(state.db(), key)
        .await?
        .map(RoleDto::from)
        .ok_or(AppError::NotFound)
}

fn validate_name(name: &str) -> AppResult<String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 128 {
        return Err(AppError::field("name", "use 1–128 characters"));
    }
    Ok(name.to_owned())
}

/// Validates patterns and removes duplicates.
fn validate_permissions(state: &AppState, permissions: &[String]) -> AppResult<Vec<String>> {
    let known: Vec<String> = catalog(state).into_iter().map(|p| p.key).collect();
    let mut out: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    for p in permissions {
        let p = p.trim();
        match validate_pattern(p, |k| known.iter().any(|c| c == k)) {
            Ok(()) if !out.iter().any(|o| o == p) => out.push(p.to_owned()),
            Ok(()) => {}
            Err(message) => errors.push(FieldError {
                field: "permissions".into(),
                message,
            }),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(AppError::Validation(errors))
    }
}

/// Key of a new role from the name (`Správce knihovny` → `spravce-knihovny`, possibly with a number).
async fn new_key(state: &AppState, name: &str) -> AppResult<String> {
    let mut base = String::new();
    for c in name.to_lowercase().chars() {
        let c = match c {
            'á' | 'ä' => 'a',
            'č' => 'c',
            'ď' => 'd',
            'é' | 'ě' => 'e',
            'í' => 'i',
            'ĺ' | 'ľ' => 'l',
            'ň' => 'n',
            'ó' | 'ô' => 'o',
            'ř' | 'ŕ' => 'r',
            'š' => 's',
            'ť' => 't',
            'ú' | 'ů' => 'u',
            'ý' => 'y',
            'ž' => 'z',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            base.push(c);
        } else if !base.ends_with('-') && !base.is_empty() {
            base.push('-');
        }
    }
    let base: String = base.trim_end_matches('-').chars().take(48).collect();
    let base = if base.is_empty() {
        "role".to_owned()
    } else {
        base
    };
    for n in 1.. {
        let key = if n == 1 {
            base.clone()
        } else {
            format!("{base}-{n}")
        };
        if key != ADMIN_ROLE && key != USER_ROLE && db::get(state.db(), &key).await?.is_none() {
            return Ok(key);
        }
    }
    unreachable!("infinite range")
}

/// Role content restriction (API input).
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct ContentInput {
    /// Only these roots or folders (`null` = the whole library).
    pub library_access: Option<Vec<LocationDto>>,
    /// Highest allowed age (`null` = unrestricted).
    pub max_age: Option<u8>,
    /// Titles without a rating under an age restriction (default yes).
    pub allow_unrated: Option<bool>,
}

/// Validates and normalizes locations (roots must exist, paths without `..`).
async fn validate_locations(
    state: &AppState,
    locations: Option<&[LocationDto]>,
) -> AppResult<Option<Vec<Location>>> {
    let Some(locations) = locations else {
        return Ok(None);
    };
    let mut out: Vec<Location> = Vec::new();
    for l in locations {
        if kinovna_db::roots::get(state.db(), l.root_id)
            .await?
            .is_none()
        {
            return Err(AppError::field(
                "library_access",
                "storage root does not exist",
            ));
        }
        let location = Location::normalized(l.root_id, &l.path)
            .ok_or_else(|| AppError::field("library_access", "invalid folder path"))?;
        if !out.contains(&location) {
            out.push(location);
        }
    }
    Ok(Some(out))
}

pub async fn create(
    state: &AppState,
    name: &str,
    description: &str,
    permissions: &[String],
    content: &ContentInput,
) -> AppResult<RoleDto> {
    let name = validate_name(name)?;
    let permissions = validate_permissions(state, permissions)?;
    let locations = validate_locations(state, content.library_access.as_deref()).await?;
    let key = new_key(state, &name).await?;
    db::insert(
        state.db(),
        &key,
        &db::RoleFields {
            name: &name,
            description: description.trim(),
            permissions: &permissions,
            library_access: locations.as_deref(),
            max_age: content.max_age,
            allow_unrated: content.allow_unrated.unwrap_or(true),
        },
        OffsetDateTime::now_utc(),
    )
    .await?;
    state.roles().invalidate_roles();
    get(state, &key).await
}

/// Role update; `content` = the new content restriction (`None` = unchanged).
pub async fn update(
    state: &AppState,
    key: &str,
    name: Option<&str>,
    description: Option<&str>,
    permissions: Option<&[String]>,
    content: Option<&ContentInput>,
) -> AppResult<RoleDto> {
    let role = db::get(state.db(), key).await?.ok_or(AppError::NotFound)?;
    if role.key == ADMIN_ROLE {
        return Err(AppError::Conflict(
            "the administrator role always has all permissions".into(),
        ));
    }
    let name = match name {
        Some(n) => validate_name(n)?,
        None => role.name,
    };
    let description = description.map_or(role.description, |d| d.trim().to_owned());
    let permissions = match permissions {
        Some(p) => validate_permissions(state, p)?,
        None => role.permissions.0.clone(),
    };
    let (locations, max_age, allow_unrated) = match content {
        Some(c) => (
            validate_locations(state, c.library_access.as_deref()).await?,
            c.max_age,
            c.allow_unrated.unwrap_or(true),
        ),
        None => (
            role.library_access.as_ref().map(|l| l.0.clone()),
            role.max_age,
            role.allow_unrated,
        ),
    };
    db::update(
        state.db(),
        key,
        &db::RoleFields {
            name: &name,
            description: &description,
            permissions: &permissions,
            library_access: locations.as_deref(),
            max_age,
            allow_unrated,
        },
        OffsetDateTime::now_utc(),
    )
    .await?;
    state.roles().invalidate_roles();
    get(state, key).await
}

/// Deleting a custom role; users must not remain with it.
pub async fn delete(state: &AppState, key: &str) -> AppResult<()> {
    let role = db::get(state.db(), key).await?.ok_or(AppError::NotFound)?;
    if role.builtin {
        return Err(AppError::Conflict(
            "built-in roles cannot be deleted".into(),
        ));
    }
    if role.user_count > 0 {
        return Err(AppError::Conflict(format!(
            "the role is assigned to {} user(s), assign them another role first",
            role.user_count
        )));
    }
    db::delete(state.db(), key).await?;
    state.roles().invalidate_roles();
    Ok(())
}

/// Does the role exist (for assignment to a user)?
pub async fn exists(state: &AppState, key: &str) -> AppResult<bool> {
    Ok(db::get(state.db(), key).await?.is_some())
}
