//! Plugin integration test (processes like Terraform providers): builds the Histra plugin, packages
//! it, installs via the API and goes through its functions against a mock service; then disable/enable at
//! runtime, a catalog with a SHA-256 check and uninstallation.

mod common;

use std::sync::OnceLock;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::plugins::{plugin_package, requests, run_task};
use common::{TestApp, token};
use kinovna_plugins::package;
use serde_json::{Value, json};
use sqlx::MySqlPool;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "hst_test_token";
const IMDB: &str = "tt0137523";

fn histra_package() -> &'static [u8] {
    static PACKAGE: OnceLock<Vec<u8>> = OnceLock::new();
    PACKAGE.get_or_init(|| plugin_package("histra"))
}

async fn ok(server: &MockServer, verb: &str, route: &str, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .and(header("authorization", format!("Bearer {TOKEN}").as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

fn ids(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|g| g["id"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn plugin_lifecycle_and_histra(pool: MySqlPool) {
    let package = histra_package();
    let server = MockServer::start().await;
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");

    // 1. package preview: what it is and what permissions it wants
    let res = app
        .send_bytes(
            Method::POST,
            "/api/v1/admin/plugins/inspect",
            &admin,
            "application/zip",
            package.to_vec(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["id"], "histra");
    assert_eq!(
        res.body["permissions"],
        json!(["library.read", "library.write", "lists", "network"])
    );
    assert!(res.body["installed_version"].is_null());
    let res = app
        .send_bytes(
            Method::POST,
            "/api/v1/admin/plugins/inspect",
            &admin,
            "application/zip",
            b"nope".to_vec(),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);

    // 2. installation: the process runs and the plugin is wired in without a restart
    let res = app
        .send_bytes(
            Method::POST,
            "/api/v1/admin/plugins/upload",
            &admin,
            "application/zip",
            package.to_vec(),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["running"], true, "{}", res.raw);
    assert_eq!(res.body["has_user_settings"], true);
    assert_eq!(
        res.body["permissions"],
        json!(["library.read", "library.write", "lists", "network"])
    );
    let tasks = app.get("/api/v1/admin/tasks", Some(&admin)).await.body;
    assert!(ids(&tasks).contains(&"plugin.histra.sync".to_owned()));
    // the plugin setting is in the server settings registry: the service address to the mock
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { "plugin.histra.base_url": server.uri() } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // movie with an IMDb ID
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Fight Club" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    app.call(
        Method::PATCH,
        &format!("/api/v1/admin/items/{item}"),
        Some(&admin),
        Some(json!({ "imdb_id": IMDB, "runtime_minutes": 100 })),
    )
    .await;

    // 3. account linking in the profile (verification goes through the plugin process)
    let res = app.get("/api/v1/me/integrations", Some(&admin)).await;
    assert_eq!(ids(&res.body), vec!["plugin.histra"], "{}", res.raw);
    ok(
        &server,
        "GET",
        "/api/v1/auth/me",
        json!({ "display_name": "michalss" }),
    )
    .await;
    let res = app
        .post(
            "/api/v1/me/integrations/plugin.histra/test",
            Some(&admin),
            json!({ "values": { "plugin.histra.token": TOKEN } }),
        )
        .await;
    assert_eq!(res.body["ok"], true, "{}", res.raw);
    assert!(
        res.body["items"][0]["message"]
            .as_str()
            .unwrap()
            .contains("michalss")
    );
    let res = app
        .put(
            "/api/v1/me/integrations/plugin.histra",
            Some(&admin),
            json!({ "values": { "plugin.histra.token": TOKEN } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // 4. scrobble in the order start → pause → stop
    ok(&server, "POST", "/api/v1/scrobble", json!({})).await;
    ok(&server, "POST", "/api/v1/watched", json!({})).await;
    ok(&server, "DELETE", "/api/v1/watched", json!({})).await;
    // a seek goes immediately (without the interval and server throttling) as a continuation with a new position
    for (event, position) in [
        ("start", 0),
        ("pause", 1_500_000),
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
    let scrobbles = requests(&server, "POST", "/api/v1/scrobble", 4).await;
    let actions: Vec<&str> = scrobbles
        .iter()
        .map(|s| s["action"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        ["start", "pause", "start", "stop"],
        "{scrobbles:?}"
    );
    assert_eq!(scrobbles[2]["progress"], 50.0);
    assert_eq!(scrobbles[0]["movie"]["imdb"], IMDB);
    assert_eq!(scrobbles[3]["progress"], 95.0);
    assert!(
        requests(&server, "POST", "/api/v1/watched", 1)
            .await
            .is_empty()
    );

    // 5. a manual watched goes to Histra
    let watched = format!("/api/v1/items/{item}/watched");
    app.call(Method::DELETE, &watched, Some(&admin), None).await;
    app.post(&watched, Some(&admin), json!({})).await;
    assert_eq!(
        requests(&server, "POST", "/api/v1/watched", 1).await,
        vec![json!({ "movie": { "imdb": IMDB } })]
    );

    // 6. watchlist: Kinovna "Want to watch" is sent to Histra immediately; a new custom list
    // is attempted to be created (the token does not allow lists → no error)
    ok(&server, "POST", "/api/v1/watchlist", json!({})).await;
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/items/{item}/watchlist"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let added = requests(&server, "POST", "/api/v1/watchlist", 1).await;
    assert_eq!(added, vec![json!({ "imdb": IMDB, "media_type": "movie" })]);
    Mock::given(method("GET"))
        .and(path("/api/v1/lists"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({ "error": { "code": "unauthenticated" } })),
        )
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/v1/lists"))
        .respond_with(
            ResponseTemplate::new(401)
                .set_body_json(json!({ "error": { "code": "unauthenticated" } })),
        )
        .mount(&server)
        .await;
    let res = app
        .post(
            "/api/v1/me/lists",
            Some(&admin),
            json!({ "name": "Večery" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    // watchlist on Histra during sync: a title from Histra is added to Kinovna
    ok(
        &server,
        "GET",
        "/api/v1/watchlist",
        json!({ "entries": [ { "media_type": "movie", "media_id": 77, "external_ids": { "imdb": "tt0209144" } } ] }),
    )
    .await;

    // 7. the plugin's scheduled job: history import on behalf of the plugin (no echo)
    app.call(Method::DELETE, &watched, Some(&admin), None).await;
    requests(&server, "DELETE", "/api/v1/watched", 2).await;
    ok(&server, "POST", "/api/v1/sync/watched", json!({})).await;
    ok(&server, "POST", "/api/v1/sync/unwatched", json!({})).await;
    // a partly watched second movie on another device → position in Kinovna
    let second = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Memento" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    app.call(
        Method::PATCH,
        &format!("/api/v1/admin/items/{second}"),
        Some(&admin),
        Some(json!({ "imdb_id": "tt0209144", "runtime_minutes": 100 })),
    )
    .await;
    ok(
        &server,
        "GET",
        "/api/v1/scrobble/continue",
        json!({ "items": [ { "progress": 40, "paused": true, "updated_at": "2026-11-02T18:00:00+01:00",
                             "external_ids": { "imdb": "tt0209144" } } ] }),
    )
    .await;
    ok(
        &server,
        "GET",
        "/api/v1/scrobble/episodes/continue",
        json!({ "items": [] }),
    )
    .await;
    ok(
        &server,
        "GET",
        "/api/v1/tracking/history",
        // watched on Histra after cancelling in Kinovna (an older watch would not override the cancellation)
        json!({ "entries": [ { "kind": "movie", "watched_at": time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339).unwrap(),
            "media_id": 59, "external_ids": { "imdb": IMDB } } ] }),
    )
    .await;
    let run = run_task(&app, &admin, "plugin.histra.sync").await;
    assert_eq!(run["status"], "completed", "{run}");
    assert_eq!(run["result"]["imported"], 1, "{run}");
    assert_eq!(
        run["result"]["unexported"], 0,
        "the first sync never bulk-sends unwatched (it went live already): {run}"
    );
    assert_eq!(run["result"]["positions"], 1, "{run}");
    let second = app
        .get(&format!("/api/v1/items/{second}"), Some(&admin))
        .await;
    assert_eq!(
        second.body["user_data"]["position_ms"], 2_400_000,
        "{}",
        second.raw
    );
    let lists = app.get("/api/v1/me/lists", Some(&admin)).await.body;
    let watchlist = lists
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["kind"] == "watchlist")
        .unwrap();
    assert_eq!(
        watchlist["item_count"], 2,
        "Histra watchlist merged: {lists}"
    );
    assert_eq!(run["result"]["lists_unavailable"], true, "{run}");
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    assert_eq!(detail.body["user_data"]["watched"], true);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        requests(&server, "POST", "/api/v1/watched", 1).await.len(),
        1,
        "no echo"
    );

    // after matching Histra stored its own ID and sends it preferentially next time
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    assert!(
        detail.body["external_ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["provider"] == "histra" && e["id"] == "59"),
        "{}",
        detail.raw
    );
    app.call(Method::DELETE, &watched, Some(&admin), None).await;
    let unmarks = requests(&server, "DELETE", "/api/v1/watched", 3).await;
    assert_eq!(
        unmarks.last().unwrap()["movie"]["histra"],
        59,
        "{unmarks:?}"
    );

    // 8. disable at runtime: the plugin disappears from the core, enabling brings it back
    let res = app
        .post(
            "/api/v1/admin/plugins/histra/disable",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["running"], false);
    assert!(ids(&app.get("/api/v1/me/integrations", Some(&admin)).await.body).is_empty());
    assert_eq!(
        app.get(&format!("/api/v1/items/{item}/actions"), Some(&admin))
            .await
            .body,
        json!([])
    );
    let tasks = app.get("/api/v1/admin/tasks", Some(&admin)).await.body;
    assert!(!ids(&tasks).contains(&"plugin.histra.sync".to_owned()));
    let res = app
        .post(
            "/api/v1/admin/plugins/histra/enable",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.body["running"], true, "{}", res.raw);
    // the setting survived disabling
    let res = app.get("/api/v1/me/integrations", Some(&admin)).await;
    assert_eq!(res.body[0]["secrets"]["plugin.histra.token"], true);

    // 9. a catalog like Terraform Registry: a wrong checksum is rejected
    let (os, arch) = package::platform();
    let version = package::read_manifest(package).unwrap().version;
    let index = |sha: &str| {
        json!({ "name": "Test", "plugins": [ { "id": "histra", "name": "Histra.net", "permissions": ["network"],
            "versions": [ { "version": version, "protocol": 1,
                "platforms": [ { "os": os, "arch": arch, "url": "histra/histra.zip", "sha256": sha } ] } ] } ] })
    };
    let catalog = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/histra/histra.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(package.to_vec()))
        .mount(&catalog)
        .await;
    Mock::given(method("GET"))
        .and(path("/index.json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(index("00ff")))
        .up_to_n_times(2)
        .mount(&catalog)
        .await;
    let catalog_url = format!("{}/index.json", catalog.uri());
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { "plugins.catalogs": { "Test": catalog_url } } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let res = app.get("/api/v1/admin/plugins/catalog", Some(&admin)).await;
    assert_eq!(
        res.body["entries"][0]["latest_version"],
        version.as_str(),
        "{}",
        res.raw
    );
    assert_eq!(
        res.body["entries"][0]["installed_version"],
        version.as_str()
    );
    assert_eq!(res.body["entries"][0]["update_available"], false);
    let install = json!({ "catalog_url": catalog_url, "id": "histra" });
    let res = app
        .post(
            "/api/v1/admin/plugins/install",
            Some(&admin),
            install.clone(),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.raw);
    assert!(res.raw.contains("checksum"), "{}", res.raw);
    Mock::given(method("GET"))
        .and(path("/index.json"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(index(&package::sha256_hex(package))),
        )
        .mount(&catalog)
        .await;
    let res = app
        .post("/api/v1/admin/plugins/install", Some(&admin), install)
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["source"], "catalog");
    assert_eq!(res.body["running"], true);

    // 10. uninstallation with data cleanup
    let res = app
        .call(
            Method::DELETE,
            "/api/v1/admin/plugins/histra?purge=true",
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get("/api/v1/admin/plugins", Some(&admin)).await.body,
        json!([])
    );
    assert!(ids(&app.get("/api/v1/me/integrations", Some(&admin)).await.body).is_empty());
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM user_settings")
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert_eq!(left, 0, "purge removes user settings");
    assert!(!app.dir.path().join("plugins").join("histra").exists());
}
