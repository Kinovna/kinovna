//! Web UI bundled into the binary (server specification 5.21, ch. 7).
//!
//! The SvelteKit build (`web/build`) is embedded into the binary in a release build; in debug
//! `rust-embed` reads it from disk, so `pnpm build` is enough without recompiling the server.

use axum::body::Body;
use axum::http::{HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "$KINOVNA_WEB_DIR"]
#[allow_missing = true]
struct Assets;

/// SPA fallback for client router paths.
const FALLBACK: &str = "200.html";

fn file(path: &str) -> Option<Response> {
    let asset = Assets::get(path)?;
    let mime = asset.metadata.mimetype();
    // files with a hash in the name never change
    let cache = if path.starts_with("_app/immutable/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let mut response = Body::from(asset.data.into_owned()).into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(mime) {
        headers.insert(header::CONTENT_TYPE, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    Some(response)
}

/// Server fallback: static UI files, otherwise `200.html`. Unknown `/api/*` stays a 404 problem+json.
pub async fn serve(uri: Uri) -> Response {
    let path = uri.path().trim_start_matches('/');
    if path.starts_with("api/") {
        return kinovna_api::error::problem_response(
            StatusCode::NOT_FOUND,
            "not_found",
            None,
            vec![],
        );
    }
    if let Some(response) = file(path) {
        return response;
    }
    // last segment with an extension = missing file, not a client route
    let looks_like_file = path.rsplit('/').next().is_some_and(|s| s.contains('.'));
    if !looks_like_file && let Some(response) = file(FALLBACK) {
        return response;
    }
    (
        StatusCode::NOT_FOUND,
        "web UI is not built (run `pnpm build` in clients/)",
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn unknown_api_paths_stay_problem_json() {
        let res = serve(Uri::from_static("/api/v1/nic")).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
    }

    #[tokio::test]
    async fn missing_assets_are_not_served_as_spa() {
        let res = serve(Uri::from_static("/_app/neexistuje.js")).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }
}
