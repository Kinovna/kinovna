//! Token issuing (login, refresh, pairing, first-run wizard).

use kinovna_db::devices::{self, NewDevice};
use kinovna_db::users::UserRow;
use kinovna_domain::auth::{issue_access_token, new_refresh_token};
use kinovna_domain::settings::keys;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::dto::{DeviceInfo, TokenResponse, UserDto};
use crate::state::AppState;

/// How the device was created (shown in device management).
#[derive(Debug, Clone, Copy)]
pub enum Origin {
    Login,
    Pairing,
    Setup,
    Impersonation,
}

impl Origin {
    fn as_str(self) -> &'static str {
        match self {
            Self::Login => "login",
            Self::Pairing => "pairing",
            Self::Setup => "setup",
            Self::Impersonation => "impersonation",
        }
    }
}

/// Creates a user's device.
pub async fn create_device(
    conn: &mut sqlx::MySqlConnection,
    user_id: Uuid,
    device: &DeviceInfo,
    origin: Origin,
    now: OffsetDateTime,
) -> sqlx::Result<Uuid> {
    let id = Uuid::now_v7();
    devices::insert(
        conn,
        &NewDevice {
            id,
            user_id,
            name: device.name.trim(),
            platform: device.platform.as_str(),
            app_version: device.app_version.as_deref(),
            origin: origin.as_str(),
            now,
        },
    )
    .await?;
    Ok(id)
}

/// Issues an access token and a new refresh token for the device (within the caller's transaction).
pub async fn issue_tokens(
    state: &AppState,
    conn: &mut sqlx::MySqlConnection,
    user: UserRow,
    device_id: Uuid,
    now: OffsetDateTime,
) -> sqlx::Result<TokenResponse> {
    let settings = state.settings().snapshot();
    let access_ttl = Duration::minutes(settings.int(keys::ACCESS_TOKEN_MINUTES));
    let refresh_ttl = Duration::days(settings.int(keys::REFRESH_TOKEN_DAYS));

    let access_token = issue_access_token(
        state.secrets().current().jwt_key(),
        user.id,
        device_id,
        &user.role,
        now,
        access_ttl,
    );
    let (refresh_token, hash) = new_refresh_token();
    devices::insert_refresh_token(&mut *conn, device_id, &hash, now + refresh_ttl).await?;
    devices::touch(&mut *conn, device_id, now).await?;

    Ok(TokenResponse {
        access_token,
        refresh_token,
        token_type: "Bearer",
        expires_in: access_ttl.whole_seconds(),
        device_id,
        user: UserDto::from(user),
    })
}
