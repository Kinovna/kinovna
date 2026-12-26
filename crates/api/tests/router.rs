//! Router tests without a database (the pool connects only on the first query).

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::TestApp;
use sqlx::mysql::MySqlPoolOptions;
use tower::ServiceExt;

async fn app() -> TestApp {
    let pool = MySqlPoolOptions::new()
        .connect_lazy("mysql://nobody@127.0.0.1:1/none")
        .expect("lazy pool");
    TestApp::with_pool(pool, false).await
}

#[tokio::test]
async fn health_is_ok_and_has_request_id() {
    let app = app().await;
    let res = app
        .router
        .clone()
        .oneshot(Request::get("/health").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(res.headers().contains_key("x-request-id"));
}

#[tokio::test]
async fn request_id_is_propagated() {
    let app = app().await;
    let res = app
        .router
        .clone()
        .oneshot(
            Request::get("/health")
                .header("x-request-id", "abc-123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.headers()["x-request-id"], "abc-123");
}

#[tokio::test]
async fn unknown_route_is_problem_json() {
    let app = app().await;
    let res = app
        .router
        .clone()
        .oneshot(
            Request::get("/api/v1/does-not-exist")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        res.headers()[header::CONTENT_TYPE],
        "application/problem+json"
    );
}

#[tokio::test]
async fn docs_and_spec_are_served() {
    let app = app().await;
    assert_eq!(app.get("/api/v1/docs", None).await.status, StatusCode::OK);
    assert_eq!(
        app.get("/api/v1/openapi.json", None).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn protected_routes_require_token() {
    let app = app().await;
    let res = app.get("/api/v1/me", None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.body["code"], "missing_token");
    let res = app.get("/api/v1/admin/settings", Some("nesmysl")).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert_eq!(res.body["code"], "invalid_token");
}

/// The generated client names operations by `operationId`; a duplicate would overwrite one.
#[test]
fn operation_ids_are_unique() {
    let spec = serde_json::to_value(kinovna_api::openapi()).unwrap();
    let mut seen = std::collections::HashMap::new();
    for (path, item) in spec["paths"].as_object().unwrap() {
        for (method, op) in item.as_object().unwrap() {
            if let Some(id) = op.get("operationId").and_then(|v| v.as_str())
                && let Some(other) = seen.insert(id.to_owned(), format!("{method} {path}"))
            {
                panic!("operationId {id} is used by {other} and {method} {path}");
            }
        }
    }
}

/// `openapi/openapi.json` must match the code. After an API change regenerate:
/// `cargo run -q --bin kinovna -- openapi > ../openapi/openapi.json`
#[test]
fn committed_openapi_matches_code() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../openapi/openapi.json");
    let committed = std::fs::read_to_string(path).expect("openapi/openapi.json exists");
    let generated = serde_json::to_string_pretty(&kinovna_api::openapi()).unwrap();
    assert_eq!(
        committed.replace("\r\n", "\n").trim_end(),
        generated,
        "openapi/openapi.json is outdated, regenerate it with `cargo run -q --bin kinovna -- openapi > ../openapi/openapi.json`"
    );
}

/// Response to a request from a foreign origin (a TV app from `file://` sends `Origin: null`).
async fn cross_origin(
    app: &TestApp,
    method: &str,
    uri: &str,
    extra: &[(&str, &str)],
) -> axum::http::Response<Body> {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::ORIGIN, "null");
    for (name, value) in extra {
        req = req.header(*name, *value);
    }
    app.router
        .clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn allow_origin(res: &axum::http::Response<Body>) -> Vec<String> {
    res.headers()
        .get_all(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .iter()
        .map(|v| v.to_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn api_allows_cross_origin_clients_without_credentials() {
    let app = app().await;
    // preflight with sign-in (without a database query, the CORS layer answers)
    let res = cross_origin(
        &app,
        "OPTIONS",
        "/api/v1/items",
        &[
            ("access-control-request-method", "GET"),
            (
                "access-control-request-headers",
                "authorization,content-type",
            ),
        ],
    )
    .await;
    assert!(res.status().is_success(), "{}", res.status());
    assert_eq!(allow_origin(&res), ["*"]);
    let allowed = res.headers()[header::ACCESS_CONTROL_ALLOW_HEADERS]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(
        allowed.contains("authorization") && allowed.contains("content-type"),
        "{allowed}"
    );
    assert!(
        !res.headers()
            .contains_key(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
    );
    // uploading parts (PUT) passes the preflight
    let res = cross_origin(
        &app,
        "OPTIONS",
        "/api/v1/uploads/00000000-0000-0000-0000-000000000000?offset=0",
        &[("access-control-request-method", "PUT")],
    )
    .await;
    assert!(res.status().is_success(), "{}", res.status());

    // an error (without sign-in) carries CORS too, so the client can read the reason
    let res = cross_origin(&app, "GET", "/api/v1/me", &[]).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(allow_origin(&res), ["*"]);
    let exposed = res.headers()[header::ACCESS_CONTROL_EXPOSE_HEADERS]
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    assert!(exposed.contains("x-request-id"), "{exposed}");

    let res = cross_origin(&app, "GET", "/health", &[]).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(allow_origin(&res), ["*"]);
}

#[tokio::test]
async fn media_keep_their_own_cors_once() {
    let app = app().await;
    // media have their own CORS (only GET/HEAD): the header once, not duplicated
    let res = cross_origin(
        &app,
        "GET",
        "/api/v1/stream/00000000-0000-0000-0000-000000000000?exp=1&sig=x",
        &[],
    )
    .await;
    assert_eq!(allow_origin(&res), ["*"]);
    let res = cross_origin(
        &app,
        "OPTIONS",
        "/api/v1/stream/00000000-0000-0000-0000-000000000000",
        &[("access-control-request-method", "DELETE")],
    )
    .await;
    let methods = res
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_METHODS)
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    assert!(!methods.contains("DELETE"), "{methods}");
}

/// Texts are compressed only on request; media, downloads, ranges and live events never.
#[tokio::test]
async fn compresses_only_texts_on_request() {
    use axum::Router;
    use axum::routing::get;

    let text = "{\"title\":\"Pohádka\"}".repeat(500);
    let plain = text.clone();
    let answer = move |status: StatusCode, headers: Vec<(header::HeaderName, &'static str)>| {
        let body = text.clone();
        get(move || async move {
            let mut res = axum::http::Response::new(Body::from(body));
            *res.status_mut() = status;
            for (name, value) in headers {
                res.headers_mut().insert(name, value.parse().unwrap());
            }
            res
        })
    };
    let kind = |v| (header::CONTENT_TYPE, v);
    let (ok, partial) = (StatusCode::OK, StatusCode::PARTIAL_CONTENT);
    let router = Router::new()
        .route("/json", answer(ok, vec![kind("application/json")]))
        .route(
            "/js",
            answer(ok, vec![kind("text/javascript; charset=utf-8")]),
        )
        .route("/video", answer(ok, vec![kind("video/x-matroska")]))
        .route("/events", answer(ok, vec![kind("text/event-stream")]))
        .route(
            "/hls",
            answer(ok, vec![kind("application/vnd.apple.mpegurl")]),
        )
        .route("/subtitles", answer(ok, vec![kind("text/vtt")]))
        .route("/image", answer(ok, vec![kind("image/webp")]))
        .route("/range", answer(partial, vec![kind("application/json")]))
        .route(
            "/file",
            answer(
                ok,
                vec![
                    kind("application/json"),
                    (header::CONTENT_DISPOSITION, "attachment; filename=a.json"),
                ],
            ),
        );
    let router = router.route(
        "/small",
        get(|| async {
            (
                [(header::CONTENT_TYPE, "application/json")],
                "{\"status\":\"ok\"}",
            )
        }),
    );
    let router = kinovna_api::compression::compress(router);
    let call = async |path: &str, accept: Option<&str>| {
        let mut req = Request::get(path);
        if let Some(accept) = accept {
            req = req.header(header::ACCEPT_ENCODING, accept);
        }
        let res = router
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let encoding = res
            .headers()
            .get(header::CONTENT_ENCODING)
            .map(|v| v.to_str().unwrap().to_owned());
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap();
        (encoding, bytes)
    };
    for (path, accept, expected) in [
        ("/json", "gzip", "gzip"),
        ("/json", "gzip, deflate, br", "br"),
        ("/js", "gzip", "gzip"),
    ] {
        let (encoding, bytes) = call(path, Some(accept)).await;
        assert_eq!(encoding.as_deref(), Some(expected), "{path}");
        assert!(bytes.len() * 5 < plain.len(), "{path}: {}", bytes.len());
    }
    // a short answer would only grow
    let (encoding, bytes) = call("/small", Some("gzip, br")).await;
    assert_eq!((encoding, bytes.len()), (None, 15));
    // a client that does not ask gets the same bytes as without compression
    assert_eq!(call("/json", None).await, (None, plain.clone().into()));
    for path in [
        "/video",
        "/events",
        "/hls",
        "/subtitles",
        "/image",
        "/range",
        "/file",
    ] {
        let (encoding, bytes) = call(path, Some("gzip, br")).await;
        assert_eq!(encoding, None, "{path}");
        assert_eq!(bytes, plain, "{path}");
    }
}
