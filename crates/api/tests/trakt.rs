//! Integration test of the Trakt plugin against a mock API: Trakt IDs on titles, account linking by code
//! (device flow), scrobble, live changes, sync and unlinking.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::plugins::{plugin_package, requests, run_task};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const CLIENT_ID: &str = "trakt-client-id";
const ACCESS: &str = "trakt-access-token";
const FIGHT_CLUB: &str = "tt0137523";
const MEMENTO: &str = "tt0209144";

/// Response to an app request (without a user sign-in).
async fn app_route(server: &MockServer, verb: &str, route: &str, status: u16, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .and(header("trakt-api-key", CLIENT_ID))
        .and(header("trakt-api-version", "2"))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

/// Response to a signed-in user's request.
async fn user_route(server: &MockServer, verb: &str, route: &str, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .and(header("trakt-api-key", CLIENT_ID))
        .and(header("authorization", format!("Bearer {ACCESS}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn movie(app: &TestApp, admin: &str, title: &str, imdb: &str) -> String {
    let id = app
        .post(
            "/api/v1/admin/items",
            Some(admin),
            json!({ "kind": "movie", "title": title }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{id}"),
            Some(admin),
            Some(json!({ "imdb_id": imdb, "runtime_minutes": 100 })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    id
}

async fn trakt_id(app: &TestApp, admin: &str, item: &str) -> Option<String> {
    for _ in 0..100 {
        let detail = app
            .get(&format!("/api/v1/items/{item}"), Some(admin))
            .await
            .body;
        if let Some(id) = detail["external_ids"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["provider"] == "trakt")
        {
            return id["id"].as_str().map(str::to_owned);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    None
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn trakt_plugin(pool: MySqlPool) {
    let package = plugin_package("trakt");
    let server = MockServer::start().await;
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");

    // 1. installation and the Trakt app (Client ID and Secret) in server settings
    let res = app
        .send_bytes(
            Method::POST,
            "/api/v1/admin/plugins/upload",
            &admin,
            "application/zip",
            package,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["running"], true, "{}", res.raw);
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": {
                "plugin.trakt.api_url": server.uri(),
                "plugin.trakt.client_id": CLIENT_ID,
                "plugin.trakt.client_secret": "trakt-secret"
            } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // 2. a new title gets a Trakt ID (and with it a Trakt link)
    app_route(
        &server,
        "GET",
        &format!("/search/imdb/{FIGHT_CLUB}"),
        200,
        json!([{ "type": "movie", "score": 1000,
                 "movie": { "title": "Fight Club", "ids": { "trakt": 432, "imdb": FIGHT_CLUB, "tmdb": 550 } } }]),
    )
    .await;
    let item = movie(&app, &admin, "Fight Club", FIGHT_CLUB).await;
    assert_eq!(trakt_id(&app, &admin, &item).await.as_deref(), Some("432"));
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await
        .body;
    let link = detail["external_ids"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["provider"] == "trakt")
        .unwrap()["url"]
        .clone();
    assert_eq!(link, "https://trakt.tv/search/trakt/432?id_type=movie");

    // 3. account linking by code: first waiting, then linked
    let res = app.get("/api/v1/me/integrations", Some(&admin)).await;
    let group = res
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == "plugin.trakt")
        .cloned()
        .unwrap();
    assert_eq!(group["account_link"], true);
    let status = app
        .get("/api/v1/me/integrations/plugin.trakt/account", Some(&admin))
        .await;
    assert_eq!(status.body["state"], "disconnected", "{}", status.raw);
    app_route(
        &server,
        "POST",
        "/oauth/device/code",
        200,
        json!({ "device_code": "dev-code", "user_code": "ABCD1234",
                "verification_url": "https://trakt.tv/activate", "expires_in": 600, "interval": 5 }),
    )
    .await;
    let start = app
        .post(
            "/api/v1/me/integrations/plugin.trakt/account",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(start.status, StatusCode::OK, "{}", start.raw);
    assert_eq!(start.body["user_code"], "ABCD1234");
    assert_eq!(start.body["verification_url"], "https://trakt.tv/activate");
    let code = requests(&server, "POST", "/oauth/device/code", 1).await;
    assert_eq!(code[0]["client_id"], CLIENT_ID);
    Mock::given(method("POST"))
        .and(path("/oauth/device/token"))
        .respond_with(ResponseTemplate::new(400))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    app_route(
        &server,
        "POST",
        "/oauth/device/token",
        200,
        json!({ "access_token": ACCESS, "token_type": "bearer", "expires_in": 7_776_000,
                "refresh_token": "refresh", "scope": "public", "created_at": 1_900_000_000 }),
    )
    .await;
    user_route(
        &server,
        "GET",
        "/users/settings",
        json!({ "user": { "username": "michalss" } }),
    )
    .await;
    let poll = app
        .post(
            "/api/v1/me/integrations/plugin.trakt/account/poll",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(poll.body["state"], "pending", "{}", poll.raw);
    let poll = app
        .post(
            "/api/v1/me/integrations/plugin.trakt/account/poll",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(poll.body["state"], "connected", "{}", poll.raw);
    assert_eq!(poll.body["account"], "michalss");
    let token_req = requests(&server, "POST", "/oauth/device/token", 2).await;
    assert_eq!(token_req[1]["code"], "dev-code");
    assert_eq!(token_req[1]["client_secret"], "trakt-secret");

    // 4. scrobble: start → pause → resume → stop, with the Trakt ID
    for action in ["start", "pause", "stop"] {
        user_route(&server, "POST", &format!("/scrobble/{action}"), json!({})).await;
    }
    for (event, position) in [
        ("start", 0),
        ("pause", 1_500_000),
        ("progress", 1_600_000),
        ("seek", 3_000_000),
        ("stop", 5_700_000),
    ] {
        let res = app
            .put(
                "/api/v1/playback/progress",
                Some(&admin),
                json!({ "media_item_id": item, "position_ms": position, "duration_ms": 6_000_000, "event": event }),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    }
    let stops = requests(&server, "POST", "/scrobble/stop", 1).await;
    assert_eq!(stops[0]["movie"]["ids"]["trakt"], 432, "{stops:?}");
    assert_eq!(stops[0]["progress"], 95.0);
    assert_eq!(
        requests(&server, "POST", "/scrobble/pause", 1).await.len(),
        1
    );
    let starts = requests(&server, "POST", "/scrobble/start", 3).await;
    assert_eq!(
        starts.len(),
        3,
        "start, resume after pause and seek: {starts:?}"
    );
    assert_eq!(starts[2]["progress"], 50.0);

    // 5. manual changes go immediately: unwatched, watched, Want to watch
    user_route(&server, "POST", "/sync/history", json!({})).await;
    user_route(&server, "POST", "/sync/history/remove", json!({})).await;
    user_route(&server, "POST", "/sync/watchlist", json!({})).await;
    let watched = format!("/api/v1/items/{item}/watched");
    app.call(Method::DELETE, &watched, Some(&admin), None).await;
    let removed = requests(&server, "POST", "/sync/history/remove", 1).await;
    assert_eq!(removed[0]["movies"][0]["ids"]["imdb"], FIGHT_CLUB);
    app.post(&watched, Some(&admin), json!({})).await;
    let added = requests(&server, "POST", "/sync/history", 1).await;
    assert_eq!(added[0]["movies"][0]["ids"]["trakt"], 432);
    app.call(
        Method::PUT,
        &format!("/api/v1/items/{item}/watchlist"),
        Some(&admin),
        None,
    )
    .await;
    let watchlist = requests(&server, "POST", "/sync/watchlist", 1).await;
    assert_eq!(watchlist[0]["movies"][0]["ids"]["trakt"], 432);

    // 6. sync: watched from Trakt, favorites from Trakt, position from another device
    app_route(
        &server,
        "GET",
        &format!("/search/imdb/{MEMENTO}"),
        200,
        json!([]),
    )
    .await;
    let memento = movie(&app, &admin, "Memento", MEMENTO).await;
    user_route(
        &server,
        "GET",
        "/sync/watched/movies",
        json!([
            { "plays": 1, "last_watched_at": "2026-11-01T20:00:00.000Z", "movie": { "ids": { "imdb": MEMENTO } } },
            { "plays": 1, "last_watched_at": "2026-11-01T21:00:00.000Z", "movie": { "ids": { "trakt": 432, "imdb": FIGHT_CLUB } } }
        ]),
    )
    .await;
    user_route(&server, "GET", "/sync/watched/shows", json!([])).await;
    user_route(&server, "GET", "/sync/playback", json!([])).await;
    user_route(&server, "GET", "/sync/watchlist/movies", json!([])).await;
    user_route(&server, "GET", "/sync/watchlist/shows", json!([])).await;
    user_route(
        &server,
        "GET",
        "/sync/favorites/movies",
        json!([{ "type": "movie", "movie": { "ids": { "imdb": MEMENTO } } }]),
    )
    .await;
    user_route(&server, "GET", "/sync/favorites/shows", json!([])).await;
    user_route(&server, "GET", "/users/me/lists", json!([])).await;
    let run = run_task(&app, &admin, "plugin.trakt.sync").await;
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(
        run["result"]["imported"], 1,
        "Memento watched on Trakt: {run}"
    );
    assert_eq!(
        run["result"]["skipped_known"], 1,
        "Fight Club is already on Trakt, not sent again: {run}"
    );
    assert_eq!(run["result"]["exported"], 0, "{run}");
    assert_eq!(
        run["result"]["lists_imported"], 1,
        "favorite from Trakt: {run}"
    );
    let detail = app
        .get(&format!("/api/v1/items/{memento}"), Some(&admin))
        .await
        .body;
    assert_eq!(detail["user_data"]["watched"], true, "{detail}");
    assert_eq!(detail["user_data"]["favorite"], true, "{detail}");

    // 6b. continuing from another device: when playback starts Kinovna asks Trakt
    if ffmpeg_available() {
        let dir = app.dir.path().join("media").join("Filmy");
        std::fs::create_dir_all(&dir).unwrap();
        generate_mkv(&dir.join("Fight.Club.1999.mkv"));
        let root = app
            .post(
                "/api/v1/admin/roots",
                Some(&admin),
                json!({ "name": "Filmy", "path": dir.to_string_lossy() }),
            )
            .await
            .body["id"]
            .clone();
        let source = json!({ "type": "local", "root_id": root, "rel_path": "Fight.Club.1999.mkv" });
        let previews = app
            .post(
                &format!("/api/v1/admin/items/{item}/sources/analyze"),
                Some(&admin),
                json!({ "sources": [source] }),
            )
            .await;
        let res = app
            .post(
                &format!("/api/v1/admin/items/{item}/sources/commit"),
                Some(&admin),
                json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"] }] }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
        user_route(
            &server,
            "GET",
            "/sync/playback/movies",
            json!([{ "progress": 40.0, "paused_at": "2030-01-01T10:00:00.000Z", "id": 1, "type": "movie",
                     "movie": { "ids": { "trakt": 432, "imdb": FIGHT_CLUB } } }]),
        )
        .await;
        let plan = app
            .post(
                "/api/v1/playback/plan",
                Some(&admin),
                json!({ "media_item_id": item }),
            )
            .await;
        assert_eq!(plan.status, StatusCode::OK, "{}", plan.raw);
        assert_eq!(plan.body["resume_source"], "Trakt", "{}", plan.raw);
        let duration = plan.body["duration_ms"].as_f64().unwrap();
        let resume = plan.body["resume_ms"].as_f64().unwrap();
        assert!((resume - duration * 0.4).abs() < 1000.0, "{}", plan.raw);
        // the position is stored in Kinovna too (the Continue row)
        let detail = app
            .get(&format!("/api/v1/items/{item}"), Some(&admin))
            .await
            .body;
        assert!(
            detail["user_data"]["position_ms"].as_f64().unwrap() > 0.0,
            "{detail}"
        );
        // an explicit start (e.g. "from the beginning") does not ask the service
        let plan = app
            .post(
                "/api/v1/playback/plan",
                Some(&admin),
                json!({ "media_item_id": item, "start_ms": 0 }),
            )
            .await;
        assert_eq!(plan.body["resume_ms"], 0);
        assert!(plan.body["resume_source"].is_null());
    }

    // 7. the matching job walks the library (Trakt does not know Memento)
    let run = run_task(&app, &admin, "plugin.trakt.match").await;
    assert_eq!(run["status"], "completed", "{run}");

    // 7b. permissions: the plugin offers `plugin.trakt.use`; a role without it does not see or use Trakt
    let catalog = app
        .get("/api/v1/admin/permissions", Some(&admin))
        .await
        .body;
    let trakt_perm = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["key"] == "plugin.trakt.use")
        .cloned()
        .unwrap_or_else(|| panic!("plugin permission missing: {catalog}"));
    assert_eq!(trakt_perm["group"], "plugins");
    assert_eq!(trakt_perm["plugin_name"], "Trakt");
    let viewer = token(&app.create_user(&admin, "divak").await, "access_token");
    let groups = |body: &Value| -> Vec<String> {
        body.as_array()
            .unwrap()
            .iter()
            .map(|g| g["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let res = app.get("/api/v1/me/integrations", Some(&viewer)).await;
    assert_eq!(groups(&res.body), vec!["plugin.trakt"], "{}", res.raw);
    let res = app
        .call(
            Method::PATCH,
            "/api/v1/admin/roles/user",
            Some(&admin),
            Some(json!({ "permissions": ["playback.download"] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let res = app.get("/api/v1/me/integrations", Some(&viewer)).await;
    assert!(groups(&res.body).is_empty(), "{}", res.raw);
    let res = app
        .get(
            "/api/v1/me/integrations/plugin.trakt/account",
            Some(&viewer),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);
    // a specific plugin can be allowed even without the others
    app.call(
        Method::PATCH,
        "/api/v1/admin/roles/user",
        Some(&admin),
        Some(json!({ "permissions": ["plugin.trakt.use"] })),
    )
    .await;
    let res = app.get("/api/v1/me/integrations", Some(&viewer)).await;
    assert_eq!(groups(&res.body), vec!["plugin.trakt"], "{}", res.raw);

    // 8. unlinking: the token is revoked and the account disappears
    app_route(&server, "POST", "/oauth/revoke", 200, json!({})).await;
    let res = app
        .call(
            Method::DELETE,
            "/api/v1/me/integrations/plugin.trakt",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let revoke = requests(&server, "POST", "/oauth/revoke", 1).await;
    assert_eq!(revoke[0]["token"], ACCESS);
    let status = app
        .get("/api/v1/me/integrations/plugin.trakt/account", Some(&admin))
        .await;
    assert_eq!(status.body["state"], "disconnected");
}
