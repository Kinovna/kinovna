//! Shared DTOs of the public API.

use kinovna_db::devices::DeviceRow;
use kinovna_db::users::UserRow;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Web,
    Windows,
    Macos,
    Linux,
    Webos,
    Tizen,
    Tvos,
    Ios,
    Androidtv,
    Android,
}

impl Platform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Windows => "windows",
            Self::Macos => "macos",
            Self::Linux => "linux",
            Self::Webos => "webos",
            Self::Tizen => "tizen",
            Self::Tvos => "tvos",
            Self::Ios => "ios",
            Self::Androidtv => "androidtv",
            Self::Android => "android",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        serde_json::from_value(serde_json::Value::String(s.to_owned())).ok()
    }
}

/// Description of a device on sign-in or pairing.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct DeviceInfo {
    /// E.g. "Living room LG", "MacBook".
    pub name: String,
    pub platform: Platform,
    pub app_version: Option<String>,
}

impl DeviceInfo {
    pub fn validate(&self, field: &str) -> AppResult<()> {
        let len = self.name.trim().chars().count();
        if !(1..=128).contains(&len) {
            return Err(AppError::field(
                format!("{field}.name"),
                "device name must be 1–128 characters",
            ));
        }
        if self.app_version.as_ref().is_some_and(|v| v.len() > 32) {
            return Err(AppError::field(
                format!("{field}.app_version"),
                "app version is too long",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct UserDto {
    pub id: Uuid,
    pub username: String,
    /// Role key (`admin`, `user` or a custom role).
    #[schema(example = "user")]
    pub role: String,
    pub disabled: bool,
    /// Self-registered account waiting for approval (enabling it approves it).
    pub approval_pending: bool,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// Selected language (`en`, `cs`, `sk`); `null` = the server's default language.
    pub language: Option<String>,
    /// Account the profile belongs to (`null` = the account's main user).
    pub owner_id: Option<Uuid>,
    /// Name shown (the profile name, otherwise the username).
    pub display_name: String,
    /// Profile avatar color (`#rrggbb`).
    pub avatar_color: Option<String>,
    /// Profile picture (`/api/v1/avatars/…`), `null` = the color circle with the initial.
    pub avatar_url: Option<String>,
    /// Access until (subscription); `null` = unrestricted.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub access_until: Option<OffsetDateTime>,
    /// Library pages per minute; `null` = the general limit, 0 = no request limits.
    pub list_rate_limit: Option<u16>,
    /// Videos playing at once (with all profiles); `null` = the general limit, 0 = unlimited.
    pub max_streams: Option<u16>,
}

/// Distinguishes a missing field (`None`) from `null` (`Some(None)`) in partial updates.
pub fn present<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// [`present`] for date and time in RFC 3339.
pub fn present_datetime<'de, D>(d: D) -> Result<Option<Option<OffsetDateTime>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    time::serde::rfc3339::option::deserialize(d).map(Some)
}

/// User names for display: a profile as "account · profile", the main user by their own name.
pub fn user_labels(rows: &[UserRow]) -> std::collections::HashMap<Uuid, String> {
    let names: std::collections::HashMap<Uuid, &str> =
        rows.iter().map(|u| (u.id, u.username.as_str())).collect();
    rows.iter()
        .map(|u| {
            let label = match u.owner_id {
                Some(owner) => format!(
                    "{} · {}",
                    names.get(&owner).copied().unwrap_or("?"),
                    u.display_name.as_deref().unwrap_or(&u.username)
                ),
                None => u.username.clone(),
            };
            (u.id, label)
        })
        .collect()
}

impl From<UserRow> for UserDto {
    fn from(u: UserRow) -> Self {
        Self {
            display_name: u.display_name.clone().unwrap_or_else(|| u.username.clone()),
            owner_id: u.owner_id,
            avatar_color: u.avatar_color,
            list_rate_limit: u.list_rate_limit,
            max_streams: u.max_streams,
            avatar_url: u.avatar_image.as_deref().map(crate::services::avatars::url),
            id: u.id,
            role: u.role,
            username: u.username,
            disabled: u.disabled,
            approval_pending: u.approval_pending,
            created_at: u.created_at,
            language: u.language,
            access_until: u.access_until,
        }
    }
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DeviceDto {
    pub id: Uuid,
    pub user_id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// Device account (main user, for a profile its owner); only in device management.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<Uuid>,
    pub name: String,
    pub platform: String,
    pub app_version: Option<String>,
    /// When the device signed in (unknown for older devices).
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub created_at: Option<OffsetDateTime>,
    /// How it signed in: `login`, `pairing`, `setup`, `impersonation`.
    pub origin: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_seen_at: Option<OffsetDateTime>,
    /// Client address at the last sign-in or token refresh.
    pub last_ip: Option<String>,
    /// The device has a valid sign-in (otherwise it must sign in again).
    pub signed_in: bool,
    /// The device the request came from.
    pub current: bool,
}

impl DeviceDto {
    pub fn new(d: DeviceRow, current_device: Option<Uuid>, username: Option<String>) -> Self {
        Self {
            current: Some(d.id) == current_device,
            id: d.id,
            user_id: d.user_id,
            username,
            account_id: None,
            name: d.name,
            platform: d.platform,
            app_version: d.app_version,
            created_at: d.created_at,
            origin: d.origin,
            last_seen_at: d.last_seen_at,
            last_ip: d.last_ip,
            signed_in: d.signed_in,
        }
    }
}

/// Sign-in tokens.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct TokenResponse {
    /// JWT for the `Authorization: Bearer` header.
    pub access_token: String,
    /// Opaque token for `POST /auth/refresh`. Changes on every use.
    pub refresh_token: String,
    pub token_type: &'static str,
    /// Access token validity in seconds.
    pub expires_in: i64,
    pub device_id: Uuid,
    pub user: UserDto,
}
