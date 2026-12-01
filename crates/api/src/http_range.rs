//! File response with full support for Range, If-Range and HEAD (server specification 5.11, 5.24).

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_domain::range::{RangeRequest, Span, parse_range};
use kinovna_extensions::ExtResult;
use kinovna_extensions::source::ByteStream;

pub struct FileMeta<'a> {
    pub size: u64,
    pub content_type: &'a str,
    /// Strong validator for `If-Range` and `ETag`.
    pub etag: Option<&'a str>,
}

/// `If-Range` with a matching ETag or without the header → Range applies. Otherwise the whole file is returned.
fn range_applies(headers: &HeaderMap, etag: Option<&str>) -> bool {
    match headers.get(header::IF_RANGE).and_then(|v| v.to_str().ok()) {
        None => true,
        Some(value) => etag.is_some_and(|e| e == value.trim()),
    }
}

pub async fn serve<F, Fut>(
    method: &Method,
    headers: &HeaderMap,
    meta: FileMeta<'_>,
    open: F,
) -> Response
where
    F: FnOnce(Option<Span>) -> Fut,
    Fut: Future<Output = ExtResult<ByteStream>>,
{
    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .filter(|_| range_applies(headers, meta.etag));
    let request = parse_range(range_header, meta.size);

    let mut out = HeaderMap::new();
    out.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(ct) = HeaderValue::from_str(meta.content_type) {
        out.insert(header::CONTENT_TYPE, ct);
    }
    if let Some(etag) = meta.etag.and_then(|e| HeaderValue::from_str(e).ok()) {
        out.insert(header::ETAG, etag);
    }

    let (status, span) = match request {
        RangeRequest::Unsatisfiable => {
            out.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{}", meta.size)).expect("ascii"),
            );
            return (StatusCode::RANGE_NOT_SATISFIABLE, out).into_response();
        }
        RangeRequest::Full => (StatusCode::OK, None),
        RangeRequest::Partial(span) => {
            out.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&span.content_range(meta.size)).expect("ascii"),
            );
            (StatusCode::PARTIAL_CONTENT, Some(span))
        }
    };
    let length = span.map_or(meta.size, |s| s.len());
    out.insert(header::CONTENT_LENGTH, HeaderValue::from(length));

    if method == Method::HEAD || length == 0 {
        return (status, out).into_response();
    }
    match open(span).await {
        Ok(stream) => (status, out, Body::from_stream(stream)).into_response(),
        Err(err) => {
            tracing::warn!(error = %err, "cannot open source");
            StatusCode::BAD_GATEWAY.into_response()
        }
    }
}
