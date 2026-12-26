//! Extractors for the signed-in user from `Authorization: Bearer <access token>` and the
//! permission check (`Allowed<perm::…>`). Permissions are taken from the user's role on every
//! request (from cache), so a role change applies immediately, not only with a new token.

use std::marker::PhantomData;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;
use kinovna_db::visibility::Visibility;
use kinovna_domain::auth::{AuthError, verify_access_token};
use kinovna_domain::permissions::PermissionSet;
use kinovna_extensions::types::{Lang, Role, UserCtx};
use uuid::Uuid;

use crate::error::AppError;
use crate::services::roles;
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct AuthUser {
    pub user_id: Uuid,
    pub device_id: Uuid,
    /// Role key (`admin`, `user`, custom).
    pub role: Arc<str>,
    pub perms: Arc<PermissionSet>,
    /// What the role can see in the library (folders, age).
    pub content: Arc<Visibility>,
}

impl AuthUser {
    /// Does the user have the permission?
    pub fn can(&self, permission: &str) -> bool {
        self.perms.allows(permission)
    }

    /// Does the user have at least one of the permissions?
    pub fn can_any(&self, permissions: &[&str]) -> bool {
        permissions.iter().any(|p| self.can(p))
    }

    /// All permissions (built-in administrator role).
    pub fn is_admin(&self) -> bool {
        self.perms.is_all()
    }

    /// User context for extensions (language and specific permissions).
    pub async fn ctx(&self, state: &AppState) -> Result<UserCtx, AppError> {
        Ok(UserCtx {
            user_id: self.user_id,
            role: if self.is_admin() {
                Role::Admin
            } else {
                Role::User
            },
            device_id: Some(self.device_id),
            lang: Some(Lang(
                crate::services::i18n::user_language(state, self.user_id).await?,
            )),
            permissions: roles::effective(state, &self.perms),
        })
    }
}

/// A request made in-process on behalf of a user (`host.system.*` API calls of plugins). Only
/// server code can put it into the request extensions; a client request never carries it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ActingAs(pub Uuid);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(ActingAs(user_id)) = parts.extensions.get::<ActingAs>().copied() {
            let user = Self::load(state, user_id, Uuid::nil())
                .await?
                .ok_or_else(|| AppError::unauthorized("invalid_token", "user does not exist"))?;
            if let Some((_, name)) = roles::identity(state, user_id).await? {
                tracing::Span::current().record("user", name.as_ref());
            }
            return Ok(user);
        }
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .ok_or_else(|| {
                AppError::unauthorized("missing_token", "missing authentication token")
            })?;
        let claims = verify_access_token(state.secrets().current().jwt_key(), token.trim())
            .map_err(|e| match e {
                AuthError::Expired => AppError::unauthorized("token_expired", "token has expired"),
                _ => AppError::unauthorized("invalid_token", "invalid token"),
            })?;
        let user = Self::load(state, claims.sub, claims.did)
            .await?
            .ok_or_else(|| AppError::unauthorized("invalid_token", "user does not exist"))?;
        // who sent the request: the name in the request record (span `http`)
        if let Some((_, name)) = roles::identity(state, claims.sub).await? {
            tracing::Span::current().record("user", name.as_ref());
        }
        crate::services::rate_limit::wait_turn(state, parts, claims.sub).await?;
        Ok(user)
    }
}

impl AuthUser {
    /// User with their current role and rights (`None` = the user does not exist). Also for
    /// calls on a user's behalf without a request (plugins, `host.system.*`).
    pub async fn load(
        state: &AppState,
        user_id: Uuid,
        device_id: Uuid,
    ) -> Result<Option<Self>, AppError> {
        let Some((role, rights)) = roles::of_user(state, user_id).await? else {
            return Ok(None);
        };
        Ok(Some(Self {
            user_id,
            device_id,
            role,
            perms: rights.perms,
            content: crate::services::profiles::content(state, user_id, rights.content).await?,
        }))
    }

    /// `Allowed<P>` for a call without a request; `Forbidden` without the permission.
    pub fn allowed<P: Permission>(self) -> Result<Allowed<P>, AppError> {
        if P::KEYS.iter().any(|k| self.can(k)) {
            Ok(Allowed(self, PhantomData))
        } else {
            Err(AppError::Forbidden)
        }
    }
}

/// Permission for `Allowed`: any of `KEYS` is enough.
pub trait Permission {
    const KEYS: &'static [&'static str];
}

/// Signed-in user with permission `P` (otherwise 403).
#[derive(Debug, Clone)]
pub struct Allowed<P: Permission>(pub AuthUser, pub PhantomData<P>);

impl<P: Permission> FromRequestParts<AppState> for Allowed<P> {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let user = AuthUser::from_request_parts(parts, state).await?;
        if !P::KEYS.iter().any(|k| user.can(k)) {
            return Err(AppError::Forbidden);
        }
        Ok(Self(user, PhantomData))
    }
}

/// Permissions for the `Allowed<…>` extractor.
pub mod perm {
    use kinovna_domain::permissions::keys;

    use super::Permission;

    macro_rules! permission {
        ($($(#[$doc:meta])* $name:ident => [$($key:expr),+];)+) => {
            $(
                $(#[$doc])*
                #[derive(Debug, Clone, Copy)]
                pub struct $name;
                impl Permission for $name {
                    const KEYS: &'static [&'static str] = &[$($key),+];
                }
            )+
        };
    }

    permission! {
        /// Server overview; system information includes it (roles from earlier versions).
        Overview => [keys::SYSTEM_OVERVIEW, keys::SYSTEM_INFO];
        /// What needs attention: the server overview, or storage management (missing files from the
        /// storage card); failed jobs only with the overview.
        Attention => [keys::SYSTEM_OVERVIEW, keys::SYSTEM_INFO, keys::STORAGE_MANAGE];
        /// Adding titles and files.
        LibraryAdd => [keys::LIBRARY_ADD];
        /// Editing titles and files.
        LibraryEdit => [keys::LIBRARY_EDIT];
        /// TMDB search (adding and re-matching).
        LibraryAddOrEdit => [keys::LIBRARY_ADD, keys::LIBRARY_EDIT];
        /// Deleting titles and files.
        LibraryDelete => [keys::LIBRARY_DELETE];
        /// Scanning and the findings queue.
        LibraryPending => [keys::LIBRARY_PENDING];
        /// Storage roots and transformations.
        Storage => [keys::STORAGE_MANAGE];
        /// List and browse roots, list transformations (adding files, storage management
        /// and restricting role content to folders).
        StorageBrowse => [
            keys::LIBRARY_ADD,
            keys::LIBRARY_EDIT,
            keys::LIBRARY_PENDING,
            keys::STORAGE_MANAGE,
            keys::ROLES_MANAGE
        ];
        /// Searching and downloading subtitles from providers.
        SubtitlesDownload => [keys::SUBTITLES_DOWNLOAD];
        /// Uploading, attaching and deleting subtitles and external tracks.
        SubtitlesUpload => [keys::SUBTITLES_UPLOAD];
        /// List of subtitle providers.
        SubtitlesAny => [keys::SUBTITLES_DOWNLOAD, keys::SUBTITLES_UPLOAD];
        /// Generating compatible audio.
        AudioGenerate => [keys::AUDIO_GENERATE];
        /// Starting jobs.
        TasksRun => [keys::TASKS_RUN];
        /// Scheduling jobs.
        TasksSchedule => [keys::TASKS_SCHEDULE];
        /// Overview of jobs and the queue.
        TasksView => [keys::TASKS_RUN, keys::TASKS_SCHEDULE];
        /// Installing and removing plugins.
        PluginsInstall => [keys::PLUGINS_INSTALL];
        /// Enabling, disabling and restarting plugins.
        PluginsConfigure => [keys::PLUGINS_CONFIGURE];
        /// Plugin overview.
        PluginsAny => [keys::PLUGINS_INSTALL, keys::PLUGINS_CONFIGURE];
        /// Server settings (all).
        Settings => [keys::SETTINGS_MANAGE];
        /// Settings: all, or only plugin groups (`plugins.configure`).
        SettingsOrPlugins => [keys::SETTINGS_MANAGE, keys::PLUGINS_CONFIGURE];
        /// Users.
        Users => [keys::USERS_MANAGE];
        /// Role management.
        Roles => [keys::ROLES_MANAGE];
        /// Overview of roles and permissions (also for assigning roles to users).
        UsersOrRoles => [keys::USERS_MANAGE, keys::ROLES_MANAGE];
        /// Devices of all users.
        Devices => [keys::DEVICES_MANAGE];
        /// System information.
        SystemInfo => [keys::SYSTEM_INFO];
        /// Logs.
        SystemLogs => [keys::SYSTEM_LOGS];
    }
}

/// Optional sign-in: `None` without the header, an error with an invalid token.
impl axum::extract::OptionalFromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Option<Self>, Self::Rejection> {
        if !parts.headers.contains_key(AUTHORIZATION) {
            return Ok(None);
        }
        <Self as FromRequestParts<AppState>>::from_request_parts(parts, state)
            .await
            .map(Some)
    }
}

/// Client address: from a reverse proxy on the local network (`X-Forwarded-For`, `X-Real-IP`),
/// otherwise the connection address. Headers from a public address are not trusted.
#[derive(Debug, Clone, Default)]
pub struct ClientIp(pub Option<String>);

impl ClientIp {
    fn resolve(parts: &Parts) -> Option<String> {
        let peer = parts
            .extensions
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip());
        let trusted_proxy = peer.is_none_or(|ip| match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
            std::net::IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
        });
        let header = |name: &str| {
            parts
                .headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .and_then(|v| v.parse::<std::net::IpAddr>().ok())
        };
        let forwarded = trusted_proxy
            .then(|| header("x-forwarded-for").or_else(|| header("x-real-ip")))
            .flatten();
        forwarded.or(peer).map(|ip| ip.to_canonical().to_string())
    }
}

impl<S: Send + Sync> FromRequestParts<S> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(Self::resolve(parts)))
    }
}

#[cfg(test)]
mod client_ip_tests {
    use super::*;
    use axum::extract::ConnectInfo;
    use axum::http::Request;

    fn ip(peer: &str, forwarded: Option<&str>) -> Option<String> {
        let mut request = Request::builder();
        if let Some(f) = forwarded {
            request = request.header("x-forwarded-for", f);
        }
        let (mut parts, ()) = request.body(()).unwrap().into_parts();
        parts
            .extensions
            .insert(ConnectInfo(peer.parse::<std::net::SocketAddr>().unwrap()));
        ClientIp::resolve(&parts)
    }

    #[test]
    fn trusts_only_local_proxies() {
        assert_eq!(
            ip("192.168.1.10:5000", Some("85.1.2.3, 10.0.0.1")).as_deref(),
            Some("85.1.2.3")
        );
        assert_eq!(
            ip("85.1.2.3:5000", Some("1.1.1.1")).as_deref(),
            Some("85.1.2.3")
        );
        assert_eq!(
            ip("[::ffff:192.168.1.5]:5000", None).as_deref(),
            Some("192.168.1.5")
        );
    }
}
