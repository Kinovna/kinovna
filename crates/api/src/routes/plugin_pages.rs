//! Plugin pages (plugin docs, "Plugin pages"): list for the menu, calls from the UI through the Kinovna
//! bridge and web UI files under a signed path.
//!
//! Access is always behind sign-in and a role: the menu shows only pages the role has permission for,
//! UI files are served only with a signature bound to the user (permission is verified again) and every
//! call from the UI goes with the user's token. The UI runs in an isolated frame (CSP `sandbox`),
//! so it cannot see the user's sign-in and cannot call the Kinovna API, only through the bridge.

use std::path::{Component, Path as FsPath, PathBuf};

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use kinovna_domain::signing::{self, Signature};
use kinovna_extensions::ExtError;
use kinovna_extensions::pages::PageArea;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::services::{plugins, roles};
use crate::state::AppState;

pub const TAG: &str = "plugins";

/// Validity of the UI page link (an open page keeps it; after it expires the menu is reloaded).
const UI_URL_TTL_SECONDS: i64 = 12 * 3600;

/// Security headers of the plugin UI: isolated origin (no access to the sign-in and the Kinovna
/// page), no network requests outside its own files, embedding only into Kinovna.
const UI_CSP: &str = "sandbox allow-scripts allow-forms allow-popups allow-downloads allow-modals; \
     default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; connect-src 'none'; \
     frame-ancestors 'self'; base-uri 'none'; form-action 'none'";

/// Menu section for a plugin page.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PageAreaDto {
    /// Extensions section.
    Extensions,
    /// Main menu (below Library and Lists).
    User,
    /// Administration.
    Admin,
}

impl From<PageArea> for PageAreaDto {
    fn from(area: PageArea) -> Self {
        match area {
            PageArea::Extensions => Self::Extensions,
            PageArea::User => Self::User,
            PageArea::Admin => Self::Admin,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PluginPageDto {
    pub plugin_id: String,
    pub plugin_name: String,
    pub id: String,
    pub title: String,
    /// Lucide icon name, empty = default.
    pub icon: String,
    /// Menu section.
    pub area: PageAreaDto,
    /// Order in the section (smaller first, ties by name).
    pub order: i32,
    /// In the Administration menu (`area = admin`; for older clients).
    pub admin: bool,
    /// Signed UI page address for the isolated frame (valid 12 h, only for this user).
    pub url: String,
}

fn ui_base(plugin_id: &str) -> String {
    format!("{}/plugin-ui/{plugin_id}", crate::API_PREFIX)
}

/// `…/plugin-ui/{plugin}/{uid}.{exp}.{sig}/{entry}`: the signature is in the path, so it is carried
/// by relative UI links too (scripts, styles, images).
fn ui_url(state: &AppState, plugin_id: &str, user_id: Uuid, entry: &str) -> String {
    let exp = OffsetDateTime::now_utc().unix_timestamp() + UI_URL_TTL_SECONDS;
    let base = ui_base(plugin_id);
    let s = signing::sign(state.secrets().current().hmac_key(), &base, user_id, exp);
    format!("{base}/{}.{}.{}/{entry}", s.uid, s.exp, s.sig)
}

/// Plugin pages the signed-in user's role may open (for the menu).
#[utoipa::path(
    get,
    path = "/plugin-pages",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<PluginPageDto>))
)]
pub async fn list_pages(
    State(state): State<AppState>,
    auth: AuthUser,
) -> AppResult<Json<Vec<PluginPageDto>>> {
    let mut out = Vec::new();
    for (plugin_id, pages) in state.extensions().plugin_pages() {
        for page in pages.pages.iter().filter(|p| auth.can(&p.permission)) {
            out.push(PluginPageDto {
                url: ui_url(&state, &plugin_id, auth.user_id, &page.entry),
                plugin_id: plugin_id.clone(),
                plugin_name: pages.plugin_name.clone(),
                id: page.id.clone(),
                title: page.title.clone(),
                icon: page.icon.clone(),
                area: page.area.into(),
                order: page.order,
                admin: page.area == PageArea::Admin,
            });
        }
    }
    Ok(Json(out))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PageCallInput {
    /// Method the plugin offers for the page (e.g. `list`).
    pub method: String,
    #[serde(default)]
    #[schema(value_type = Object)]
    pub params: Value,
}

fn call_error(err: ExtError) -> AppError {
    match err {
        ExtError::NotFound => AppError::NotFound,
        ExtError::Unauthorized(_) => AppError::Forbidden,
        ExtError::Invalid(m) | ExtError::Unsupported(m) => AppError::BadRequest(m),
        ExtError::NotConfigured(m) => AppError::Conflict(m),
        other => AppError::Unavailable(other.to_string()),
    }
}

/// Call from a plugin UI page (Kinovna bridge). The server verifies permission for the page and passes
/// the call to the plugin along with who is calling; the result is returned unchanged.
#[utoipa::path(
    post,
    path = "/plugin-pages/{plugin}/{page}/call",
    tag = TAG,
    security(("bearer" = [])),
    params(("plugin" = String, Path), ("page" = String, Path)),
    request_body = PageCallInput,
    responses(
        (status = 200, body = Object),
        (status = 400, body = Problem),
        (status = 403, body = Problem),
        (status = 404, body = Problem)
    )
)]
pub async fn call_page(
    State(state): State<AppState>,
    auth: AuthUser,
    Path((plugin_id, page_id)): Path<(String, String)>,
    Json(input): Json<PageCallInput>,
) -> AppResult<Json<Value>> {
    let pages = state
        .extensions()
        .pages_of(&plugin_id)
        .ok_or(AppError::NotFound)?;
    let page = pages.page(&page_id).ok_or(AppError::NotFound)?;
    if !auth.can(&page.permission) {
        return Err(AppError::Forbidden);
    }
    if input.method.is_empty() || input.method.len() > 64 {
        return Err(AppError::field(
            "method",
            "method name is required (max 64)",
        ));
    }
    let ctx = auth.ctx(&state).await?;
    let result = pages
        .handler
        .call(&ctx, &page_id, &input.method, input.params)
        .await
        .map_err(call_error)?;
    Ok(Json(result))
}

/// Verifies the signature from the path and that the user may still open at least one plugin page.
async fn authorize_ui(state: &AppState, plugin_id: &str, token: &str) -> AppResult<()> {
    let mut parts = token.splitn(3, '.');
    let (Some(uid), Some(exp), Some(sig)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(AppError::Forbidden);
    };
    let signature = Signature {
        uid: uid.parse().map_err(|_| AppError::Forbidden)?,
        exp: exp.parse().map_err(|_| AppError::Forbidden)?,
        sig: sig.to_owned(),
    };
    signing::verify(
        state.secrets().current().hmac_key(),
        &ui_base(plugin_id),
        &signature,
        OffsetDateTime::now_utc().unix_timestamp(),
    )
    .map_err(|_| AppError::Forbidden)?;
    let (_, rights) = roles::of_user(state, signature.uid)
        .await?
        .ok_or(AppError::Forbidden)?;
    let pages = state
        .extensions()
        .pages_of(plugin_id)
        .ok_or(AppError::NotFound)?;
    if !pages
        .pages
        .iter()
        .any(|p| rights.perms.allows(&p.permission))
    {
        return Err(AppError::Forbidden);
    }
    Ok(())
}

/// Relative path inside `ui/` without `..`, root and hidden files.
fn safe_relative(file: &str) -> Option<PathBuf> {
    let path = FsPath::new(file);
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(s) if !s.to_string_lossy().starts_with('.') => out.push(s),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

fn content_type(path: &FsPath) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Plugin web UI file (outside OpenAPI: static content for the frame, not an API).
pub async fn ui_file(
    State(state): State<AppState>,
    Path((plugin_id, token, file)): Path<(String, String, String)>,
) -> AppResult<Response> {
    authorize_ui(&state, &plugin_id, &token).await?;
    let relative = safe_relative(&file).ok_or(AppError::NotFound)?;
    let dir = plugins::ui_dir(&state, &plugin_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let path = dir.join(&relative);
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    let mut response = Body::from(bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&path)),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(UI_CSP),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // the isolated frame has an empty origin (`null`): it loads JS modules and fonts in CORS mode;
    // files are protected by the signature in the path, not the origin
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_paths_stay_inside_the_folder() {
        assert_eq!(
            safe_relative("assets/app.js"),
            Some(PathBuf::from("assets").join("app.js"))
        );
        for bad in [
            "../secret",
            "/etc/passwd",
            "a/../../b",
            ".env",
            "assets/.hidden",
            "",
        ] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
    }
}
