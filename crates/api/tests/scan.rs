//! Integration tests of the optional scan: findings go only to the approval queue, rejected ones are not
//! returned, files that disappeared leave the queue and adding to the library resolves a finding.

mod common;

use std::path::Path;
use std::time::Duration;

use axum::http::StatusCode;
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn tmdb() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/3/search/movie"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": 438631, "title": "Duna", "original_title": "Dune", "release_date": "2021-09-15" }
        ] })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/3/search/tv"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": 1399, "name": "Most!", "first_air_date": "2019-01-07" }
        ] })),
        )
        .mount(&server)
        .await;
    server
}

fn touch(dir: &Path, rel: &str) {
    let path = dir.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"not really a video").unwrap();
}

/// Starts a scan and waits for it to finish.
async fn scan(app: &TestApp, admin: &str, root: &str) -> Value {
    let uri = format!("/api/v1/admin/roots/{root}/scan");
    let res = app.post(&uri, Some(admin), json!({})).await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    for _ in 0..100 {
        let status = app.get(&uri, Some(admin)).await;
        if status.body["running"] == false {
            assert_eq!(status.body["error"], Value::Null, "{}", status.raw);
            return status.body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("scan did not finish");
}

async fn pending(app: &TestApp, admin: &str, query: &str) -> Vec<Value> {
    let res = app
        .get(&format!("/api/v1/admin/pending{query}"), Some(admin))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body.as_array().unwrap().clone()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn scan_fills_the_pending_queue_only(pool: MySqlPool) {
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    touch(&dir, "Filmy/Duna.2021.2160p.mkv");
    touch(&dir, "Serialy/Most/Most.S01E01.1080p.mkv");
    touch(&dir, "Filmy/poznamky.txt");
    touch(&dir, ".skryte/Tajne.2020.mkv");
    // unfinished download: an empty file is not offered
    std::fs::write(dir.join("Filmy/Prazdny.2020.mkv"), b"").unwrap();
    let res = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
        )
        .await;
    let root = res.body["id"].as_str().unwrap().to_owned();

    let status = scan(&app, &admin, &root).await;
    assert_eq!(
        (status["found"].as_u64(), status["added"].as_u64()),
        (Some(2), Some(2))
    );

    // the administrator (has all permissions including library.notify_pending) got the summary notification
    let mut notifications = Value::Null;
    for _ in 0..50 {
        notifications = app.get("/api/v1/me/notifications", Some(&admin)).await.body;
        if notifications["unread"] == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(notifications["unread"], 1, "{notifications}");
    assert_eq!(
        notifications["items"][0]["link"],
        format!("/admin/pending?root={root}"),
        "{notifications}"
    );

    let list = pending(&app, &admin, "").await;
    assert_eq!(list.len(), 2);
    let movie = list
        .iter()
        .find(|p| p["file_name"] == "Duna.2021.2160p.mkv")
        .unwrap();
    assert_eq!(movie["parsed"]["title"], "Duna");
    assert_eq!(movie["parsed"]["year"], 2021);
    assert_eq!(movie["suggestion"]["tmdb_id"], 438631);
    assert_eq!(movie["root_name"], "Knihovna");
    let episode = list
        .iter()
        .find(|p| p["file_name"] == "Most.S01E01.1080p.mkv")
        .unwrap();
    assert_eq!(episode["parsed"]["season"], 1);
    assert_eq!(episode["parsed"]["episode"], 1);
    assert_eq!(episode["suggestion"]["kind"], "series");

    assert!(!list.iter().any(|p| p["file_name"] == "Prazdny.2020.mkv"));

    // analysis of an empty file returns an understandable error (not "ffprobe did not recognize")
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Prázdný" }),
        )
        .await;
    let item = item.body["id"].as_str().unwrap().to_owned();
    let previews = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(&admin),
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": "Filmy/Prazdny.2020.mkv" }] }),
        )
        .await;
    assert_eq!(previews.body[0]["ok"], false, "{}", previews.raw);
    assert!(
        previews.body[0]["error"]
            .as_str()
            .unwrap()
            .contains("empty"),
        "{}",
        previews.raw
    );

    // nothing was added by the scan, the library has only the manually created item without files
    let items = app.get("/api/v1/items", Some(&admin)).await;
    assert_eq!(
        items.body["items"].as_array().map(Vec::len),
        Some(1),
        "{}",
        items.raw
    );
    let roots = app.get("/api/v1/admin/roots", Some(&admin)).await;
    assert_eq!(roots.body[0]["status"]["pending"], 2);
    assert_eq!(roots.body[0]["scan"]["added"], 2);

    // a rejected finding is not offered again
    let id = movie["id"].as_str().unwrap();
    let res = app
        .post(
            &format!("/api/v1/admin/pending/{id}/dismiss"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(pending(&app, &admin, "").await.len(), 1);
    assert_eq!(pending(&app, &admin, "?dismissed=true").await.len(), 2);
    let status = scan(&app, &admin, &root).await;
    assert_eq!(status["added"], 0);
    assert_eq!(pending(&app, &admin, "").await.len(), 1);
    let res = app
        .post(
            &format!("/api/v1/admin/pending/{id}/restore"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(pending(&app, &admin, "").await.len(), 2);

    // a deleted file disappears from the queue
    std::fs::remove_file(dir.join("Serialy/Most/Most.S01E01.1080p.mkv")).unwrap();
    let status = scan(&app, &admin, &root).await;
    assert_eq!(status["removed"], 1);
    assert_eq!(pending(&app, &admin, "").await.len(), 1);

    // a regular user does not start a scan
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let res = app
        .post(
            &format!("/api/v1/admin/roots/{root}/scan"),
            Some(&user),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn invalid_scan_schedule_is_rejected(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { "jobs.scan_cron": "x y z a b c" } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { "jobs.scan_cron": "0 0 3 * * *" } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn adding_a_found_file_resolves_it(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(&dir).unwrap();
    generate_mkv(&dir.join("Film.2020.mkv"));
    let res = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
        )
        .await;
    let root = res.body["id"].as_str().unwrap().to_owned();
    scan(&app, &admin, &root).await;
    assert_eq!(pending(&app, &admin, "").await.len(), 1);

    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Film" }),
        )
        .await;
    let item = item.body["id"].as_str().unwrap().to_owned();
    let previews = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(&admin),
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": "Film.2020.mkv" }] }),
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
    assert!(pending(&app, &admin, "").await.is_empty());

    // a file in the library is not offered by a scan again
    let status = scan(&app, &admin, &root).await;
    assert_eq!(
        (status["found"].as_u64(), status["added"].as_u64()),
        (Some(1), Some(0))
    );
}
