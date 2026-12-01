//! Shared integration test helpers: an app over a test DB and HTTP calls without a network.
#![allow(dead_code)]

pub mod plugins;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use kinovna_api::services::secrets::SecretsManager;
use kinovna_api::services::settings::{DeferredSettings, SettingsService};
use kinovna_api::services::telemetry::Telemetry;
use kinovna_api::{AppState, CoreConfig, StateParts};
use kinovna_builtin_parser::DefaultNameParser;
use kinovna_builtin_sources::{HttpSource, LocalSource};
use kinovna_builtin_tmdb::TmdbProvider;
use kinovna_builtin_transforms::{XorHeader, XorHeaderPadded};
use kinovna_domain::settings::{SettingsRegistry, keys};
use kinovna_extensions::host::SettingsView;
use kinovna_extensions::metadata::{
    ImageRef, ItemMetadata, MetadataCandidate, MetadataProvider, SearchQuery,
};
use kinovna_extensions::types::{ExternalId, ItemKind, Lang};
use kinovna_extensions::{
    ExtError, ExtResult, ExtensionRegistry, ExtensionRegistryBuilder, async_trait,
};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use tower::ServiceExt;

pub const GOOD_TOKEN: &str = "dobry-tmdb-token";
pub const ADMIN_PASSWORD: &str = "heslo-admina-123";

/// Test metadata source: only `GOOD_TOKEN` is valid.
struct FakeMetadata;

#[async_trait]
impl MetadataProvider for FakeMetadata {
    fn id(&self) -> &str {
        "fake"
    }
    fn supports(&self) -> &[ItemKind] {
        &[ItemKind::Movie]
    }
    async fn search(&self, _q: &SearchQuery) -> ExtResult<Vec<MetadataCandidate>> {
        Ok(vec![])
    }
    async fn fetch(&self, _id: &ExternalId, _lang: &Lang) -> ExtResult<ItemMetadata> {
        Err(ExtError::NotFound)
    }
    async fn images(&self, _id: &ExternalId) -> ExtResult<Vec<ImageRef>> {
        Ok(vec![])
    }
    async fn check(&self, settings: &dyn SettingsView) -> ExtResult<String> {
        match settings.get_str(keys::TMDB_TOKEN).as_deref() {
            Some(GOOD_TOKEN) => Ok("ok".into()),
            _ => Err(ExtError::Unauthorized("invalid token".into())),
        }
    }
}

/// Test HTTP servers run on localhost.
struct AllowPrivate;

impl SettingsView for AllowPrivate {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        (key == keys::HTTP_ALLOW_PRIVATE).then_some(json!(true))
    }
}

pub struct TestApp {
    pub router: Router,
    pub state: AppState,
    pub dir: tempfile::TempDir,
}

pub struct Response {
    pub status: StatusCode,
    pub body: Value,
    pub raw: String,
}

impl TestApp {
    /// App over the DB. If `load_settings`, loads settings from the DB (not with a lazy pool without a DB).
    pub async fn with_pool(pool: MySqlPool, load_settings: bool) -> Self {
        Self::build(pool, load_settings, None, |b| b).await
    }

    /// App with a real TMDB provider connected to a mock server (`wiremock`).
    pub async fn with_tmdb(pool: MySqlPool, tmdb_uri: &str) -> Self {
        Self::build(pool, true, Some(tmdb_uri), |b| b).await
    }

    /// TMDB from a mock server plus custom extensions (another metadata source etc.).
    pub async fn with_tmdb_and(
        pool: MySqlPool,
        tmdb_uri: &str,
        extend: impl FnOnce(ExtensionRegistryBuilder) -> ExtensionRegistryBuilder,
    ) -> Self {
        Self::build(pool, true, Some(tmdb_uri), extend).await
    }

    /// App with custom extensions (extension point tests).
    pub async fn with_extensions(
        pool: MySqlPool,
        extend: impl FnOnce(ExtensionRegistryBuilder) -> ExtensionRegistryBuilder,
    ) -> Self {
        Self::build(pool, true, None, extend).await
    }

    async fn build(
        pool: MySqlPool,
        load_settings: bool,
        tmdb_uri: Option<&str>,
        extend: impl FnOnce(ExtensionRegistryBuilder) -> ExtensionRegistryBuilder,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("media")).unwrap();
        let secrets = Arc::new(SecretsManager::load_or_create(dir.path()).unwrap());
        let live = Arc::new(DeferredSettings::default());
        let mut builder = extend(ExtensionRegistry::builder());
        if let Some(uri) = tmdb_uri {
            builder = builder.metadata(Arc::new(
                TmdbProvider::new(live.clone(), uri).with_image_base(format!("{uri}/img")),
            ));
        }
        let extensions = Arc::new(
            builder
                .metadata(Arc::new(FakeMetadata))
                .source(Arc::new(LocalSource))
                .source(Arc::new(HttpSource::new(Arc::new(AllowPrivate))))
                .parser(Arc::new(DefaultNameParser))
                .transform(Arc::new(XorHeader))
                .transform(Arc::new(XorHeaderPadded))
                .build(),
        );
        let internal_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let internal_addr = internal_listener.local_addr().unwrap();
        let settings = Arc::new(SettingsService::new(Arc::new(SettingsRegistry::new(
            &extensions.settings(),
        ))));
        live.set(Arc::clone(&settings));
        if load_settings {
            settings
                .reload(&pool, secrets.current().keyring())
                .await
                .unwrap();
        }
        let state = AppState::new(StateParts {
            db: pool,
            config: CoreConfig {
                data_dir: dir.path().to_owned(),
                media_base: dir.path().join("media"),
                internal_addr,
            },
            settings,
            secrets,
            extensions,
            telemetry: Telemetry::noop(),
        });
        let internal = kinovna_api::internal_router(state.clone());
        tokio::spawn(async move { axum::serve(internal_listener, internal).await });
        Self {
            router: kinovna_api::router(state.clone()),
            state,
            dir,
        }
    }

    pub async fn new(pool: MySqlPool) -> Self {
        Self::with_pool(pool, true).await
    }

    pub async fn call(
        &self,
        method: Method,
        uri: &str,
        token: Option<&str>,
        body: Option<Value>,
    ) -> Response {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(token) = token {
            req = req.header("authorization", format!("Bearer {token}"));
        }
        let req = match body {
            Some(body) => req
                .header("content-type", "application/json")
                .body(Body::from(body.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Response { status, body, raw }
    }

    /// Call with a binary body (image upload).
    pub async fn send_bytes(
        &self,
        method: Method,
        uri: &str,
        token: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Response {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", content_type)
            .body(Body::from(bytes))
            .unwrap();
        let res = self.router.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let raw = String::from_utf8_lossy(&bytes).into_owned();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        Response { status, body, raw }
    }

    /// Call with custom headers; returns a binary body (stream, images).
    pub async fn raw(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        let mut req = Request::builder().method(method).uri(uri);
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        let res = self
            .router
            .clone()
            .oneshot(req.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, headers, bytes.to_vec())
    }

    pub async fn get(&self, uri: &str, token: Option<&str>) -> Response {
        self.call(Method::GET, uri, token, None).await
    }

    pub async fn post(&self, uri: &str, token: Option<&str>, body: Value) -> Response {
        self.call(Method::POST, uri, token, Some(body)).await
    }

    pub async fn put(&self, uri: &str, token: Option<&str>, body: Value) -> Response {
        self.call(Method::PUT, uri, token, Some(body)).await
    }

    /// Finishes the wizard and returns the admin tokens.
    pub async fn setup_admin(&self) -> Value {
        let res = self
            .post(
                "/api/v1/setup",
                None,
                json!({
                    "admin": { "username": "admin", "password": ADMIN_PASSWORD },
                    "device": { "name": "Testovací prohlížeč", "platform": "web" },
                    "server_name": "Testovací kino",
                    "public_url": "https://kino.example.cz/",
                    "tmdb_token": GOOD_TOKEN,
                }),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
        res.body
    }

    pub async fn login(&self, username: &str, password: &str) -> Response {
        self.post(
            "/api/v1/auth/login",
            None,
            json!({ "username": username, "password": password, "device": { "name": "Test", "platform": "android" } }),
        )
        .await
    }

    /// Creates a regular user and returns their tokens.
    pub async fn create_user(&self, admin_token: &str, username: &str) -> Value {
        let res = self
            .post(
                "/api/v1/admin/users",
                Some(admin_token),
                json!({ "username": username, "password": "heslo-uzivatele", "role": "user" }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
        let login = self.login(username, "heslo-uzivatele").await;
        assert_eq!(login.status, StatusCode::OK, "{}", login.raw);
        login.body
    }
}

pub fn token(tokens: &Value, field: &str) -> String {
    tokens[field]
        .as_str()
        .unwrap_or_else(|| panic!("missing {field} in {tokens}"))
        .to_owned()
}

/// Mock HTTP source with `Range` support (for `wiremock`).
pub struct FileServer(pub Vec<u8>);

impl wiremock::Respond for FileServer {
    fn respond(&self, req: &wiremock::Request) -> wiremock::ResponseTemplate {
        let len = self.0.len();
        match req
            .headers
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|r| r.strip_prefix("bytes="))
        {
            Some(r) => {
                let (a, b) = r.split_once('-').unwrap();
                let start: usize = a.parse().unwrap();
                let end: usize = b.parse().map_or(len - 1, |e: usize| e.min(len - 1));
                wiremock::ResponseTemplate::new(206)
                    .insert_header(
                        "content-range",
                        format!("bytes {start}-{end}/{len}").as_str(),
                    )
                    .insert_header("accept-ranges", "bytes")
                    .set_body_bytes(self.0[start..=end].to_vec())
            }
            None => wiremock::ResponseTemplate::new(200)
                .insert_header("accept-ranges", "bytes")
                .set_body_bytes(self.0.clone()),
        }
    }
}

// ---------- test media ----------

pub fn ffmpeg_available() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Short MKV: H.264 + EAC3 5.1 (Czech) + AAC (English, commentary) + SRT subtitles.
pub fn generate_mkv(path: &std::path::Path) {
    let srt = path.with_extension("srt");
    std::fs::write(&srt, "1\n00:00:00,100 --> 00:00:00,900\nAhoj světe\n").unwrap();
    let status = std::process::Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=24:duration=1",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=1:sample_rate=48000",
        ])
        .arg("-i")
        .arg(&srt)
        .args(["-map", "0:v", "-map", "1:a", "-map", "1:a", "-map", "2:s"])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ])
        .args([
            "-c:a:0", "eac3", "-ac:a:0", "6", "-c:a:1", "aac", "-c:s", "srt",
        ])
        .args([
            "-metadata:s:a:0",
            "language=cze",
            "-metadata:s:a:1",
            "language=eng",
        ])
        .args([
            "-metadata:s:a:1",
            "title=Commentary",
            "-metadata:s:s:0",
            "language=cze",
        ])
        .arg(path)
        .status()
        .unwrap();
    assert!(status.success());
    std::fs::remove_file(srt).unwrap();
}
