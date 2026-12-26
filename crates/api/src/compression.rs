//! Compression of texts: the web UI and API answers (JSON lists shrink several times). Only for clients that
//! ask for it (`Accept-Encoding`), the others get the same bytes as before.

use axum::Router;
use axum::http::{Extensions, HeaderMap, StatusCode, Version, header};
use tower_http::CompressionLevel;
use tower_http::compression::CompressionLayer;

/// Smaller answers are not worth it (they fit into one packet).
const MIN_BYTES: u64 = 1024;

/// Adds the compression to all routes and the fallback added so far.
pub fn compress(router: Router) -> Router {
    router.layer(
        CompressionLayer::new()
            // every answer is compressed again: a fast level, not the smallest result
            .quality(CompressionLevel::Precise(4))
            .compress_when(compressible),
    )
}

/// Only listed text types. Never media, downloads and images (already compressed, and seeking needs their
/// length and ranges), live events (would wait in the buffer), playlists and subtitles (players).
fn compressible(
    status: StatusCode,
    _version: Version,
    headers: &HeaderMap,
    _extensions: &Extensions,
) -> bool {
    if status == StatusCode::PARTIAL_CONTENT
        || headers.contains_key(header::CONTENT_RANGE)
        || headers.contains_key(header::CONTENT_DISPOSITION)
    {
        return false;
    }
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    if text(header::CONTENT_LENGTH)
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|len| len < MIN_BYTES)
    {
        return false;
    }
    let mime = text(header::CONTENT_TYPE)
        .and_then(|v| v.split(';').next())
        .unwrap_or_default()
        .trim();
    matches!(
        mime,
        "application/json"
            | "application/problem+json"
            | "application/manifest+json"
            | "application/javascript"
            | "text/javascript"
            | "text/css"
            | "text/html"
            | "image/svg+xml"
    )
}
