//! S9 integration tests: move detection and relink, root watcher and live events (SSE).

mod common;

use std::time::Duration;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use http_body_util::BodyExt;
use kinovna_extensions::events::EventPayload;
use serde_json::{Value, json};
use sqlx::MySqlPool;
use tower::ServiceExt;
use uuid::Uuid;

struct Library {
    admin: String,
    root: String,
    item: String,
    file: String,
    dir: std::path::PathBuf,
}

/// A root (optionally with a watcher) and the movie "Film.2020.mkv" in the library.
async fn library(app: &TestApp, watch: bool) -> Library {
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(dir.join("Filmy")).unwrap();
    generate_mkv(&dir.join("Filmy").join("Film.2020.mkv"));
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy(), "watch_enabled": watch }),
        )
        .await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.raw);
    let root = root.body["id"].as_str().unwrap().to_owned();
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Film" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let previews = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(&admin),
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": "Filmy/Film.2020.mkv" }] }),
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
    let file = res.body[0]["file_id"].as_str().unwrap().to_owned();
    Library {
        admin,
        root,
        item,
        file,
        dir,
    }
}

async fn scan(app: &TestApp, root: &str) {
    let row = kinovna_db::roots::get(app.state.db(), Uuid::parse_str(root).unwrap())
        .await
        .unwrap()
        .unwrap();
    kinovna_api::services::scan::scan_and_wait(&app.state, row)
        .await
        .unwrap();
}

async fn pending(app: &TestApp, admin: &str) -> Vec<Value> {
    let res = app.get("/api/v1/admin/pending", Some(admin)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body.as_array().unwrap().clone()
}

async fn run_task(app: &TestApp, admin: &str, id: &str) {
    let res = app
        .post(
            &format!("/api/v1/admin/tasks/{id}/run"),
            Some(admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    for _ in 0..200 {
        let list = app.get("/api/v1/admin/tasks", Some(admin)).await.body;
        let t = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == id)
            .unwrap()
            .clone();
        if t["running"].is_null() && !t["last_run"].is_null() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("task {id} did not finish");
}

async fn version(app: &TestApp, lib: &Library) -> Value {
    app.get(&format!("/api/v1/items/{}", lib.item), Some(&lib.admin))
        .await
        .body["versions"][0]
        .clone()
}

/// Repeats `check` until it returns `Some` (the watcher works in the background).
async fn eventually<T, F, Fut>(what: &str, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    for _ in 0..150 {
        if let Some(v) = check().await {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("timed out waiting for {what}");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn moved_file_is_suggested_and_relinked(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let lib = library(&app, false).await;
    // a partly watched movie: the watch history must survive the relink
    let res = app
        .put(
            "/api/v1/playback/progress",
            Some(&lib.admin),
            json!({ "media_item_id": lib.item, "media_file_id": lib.file, "position_ms": 400,
                    "event": "progress" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // move to another folder, then a scan: the finding is suggested as a moved file
    std::fs::create_dir_all(lib.dir.join("Nove")).unwrap();
    std::fs::rename(
        lib.dir.join("Filmy").join("Film.2020.mkv"),
        lib.dir.join("Nove").join("Film (2020).mkv"),
    )
    .unwrap();
    scan(&app, &lib.root).await;
    let found = pending(&app, &lib.admin).await;
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["rel_path"], "Nove/Film (2020).mkv");
    assert_eq!(
        found[0]["moved_file"]["file_id"],
        lib.file.as_str(),
        "{}",
        found[0]
    );
    assert_eq!(found[0]["moved_file"]["item_title"], "Film");
    assert_eq!(found[0]["moved_file"]["old_path"], "Filmy/Film.2020.mkv");

    // the media check marks the file as missing
    run_task(&app, &lib.admin, "check_media").await;
    assert_eq!(version(&app, &lib).await["status"], "missing");

    // searching for a new location: by words (without diacritics and case) in all roots
    let locate = |q: &str| {
        let uri = format!("/api/v1/admin/files/{}/locate?q={q}", lib.file);
        let app = &app;
        let token = lib.admin.clone();
        async move { app.get(&uri, Some(&token)).await }
    };
    let res = locate("film%202020").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let first = &res.body["candidates"][0];
    assert_eq!(first["rel_path"], "Nove/Film (2020).mkv", "{}", res.raw);
    assert_eq!(first["root_id"], lib.root.as_str());
    assert_eq!(first["same_size"], true);
    assert_eq!(first["same_content"], true);
    assert!(first["in_library"].is_null(), "{}", res.raw);
    assert_eq!(res.body["complete"], true);
    assert_eq!(
        locate("neexistujici%20nazev").await.body["candidates"]
            .as_array()
            .unwrap()
            .len(),
        // the same size among findings in the queue is found even without a name match
        1
    );
    assert_eq!(locate("%20").await.status, StatusCode::UNPROCESSABLE_ENTITY);

    let relink = format!("/api/v1/admin/files/{}/relink", lib.file);
    let res = app
        .post(
            &relink,
            Some(&lib.admin),
            json!({ "type": "local", "root_id": lib.root, "rel_path": "Nove/neexistuje.mkv" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = app
        .post(
            &relink,
            Some(&lib.admin),
            json!({ "type": "local", "root_id": lib.root, "rel_path": "Nove/Film (2020).mkv" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["status"], "ok");
    assert_eq!(res.body["source"]["rel_path"], "Nove/Film (2020).mkv");
    assert!(
        pending(&app, &lib.admin).await.is_empty(),
        "the finding disappears"
    );
    let detail = app
        .get(&format!("/api/v1/items/{}", lib.item), Some(&lib.admin))
        .await;
    assert_eq!(
        detail.body["user_data"]["position_ms"], 400,
        "{}",
        detail.raw
    );

    // an HTTP URL can be changed only on an HTTP source
    let res = app
        .post(
            &relink,
            Some(&lib.admin),
            json!({ "type": "http", "url": "https://x.example/a.mkv" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn missing_file_finds_queued_copy(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let lib = library(&app, false).await;
    // the copy is found before the original disappears: for now only a plain finding
    std::fs::copy(
        lib.dir.join("Filmy").join("Film.2020.mkv"),
        lib.dir.join("kopie.mkv"),
    )
    .unwrap();
    scan(&app, &lib.root).await;
    let found = pending(&app, &lib.admin).await;
    assert_eq!(found.len(), 1);
    assert!(found[0]["moved_file"].is_null());

    std::fs::remove_file(lib.dir.join("Filmy").join("Film.2020.mkv")).unwrap();
    run_task(&app, &lib.admin, "check_media").await;
    let found = pending(&app, &lib.admin).await;
    assert_eq!(
        found[0]["moved_file"]["file_id"],
        lib.file.as_str(),
        "{}",
        found[0]
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn watcher_queues_files_and_syncs_tracks(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    kinovna_api::services::watcher::start(&app.state);
    let lib = library(&app, true).await;
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&lib.admin),
            json!({ "values": { "media.watch_stable_seconds": 1 } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    eventually("watcher start", || async {
        (!app.state.watchers().watched().is_empty()).then_some(())
    })
    .await;

    // a new video is queued after its size stabilizes
    std::fs::copy(
        lib.dir.join("Filmy").join("Film.2020.mkv"),
        lib.dir.join("Filmy").join("Druhy.Film.2021.mkv"),
    )
    .unwrap();
    let found = eventually("queued file", || async {
        let list = pending(&app, &lib.admin).await;
        list.into_iter()
            .find(|p| p["rel_path"] == "Filmy/Druhy.Film.2021.mkv")
    })
    .await;
    assert!(found["moved_file"].is_null(), "the original still exists");

    // subtitles next to the movie are attached and detached after deletion
    let srt = lib.dir.join("Filmy").join("Film.2020.cs.srt");
    std::fs::write(&srt, "1\n00:00:00,100 --> 00:00:00,900\nAhoj\n").unwrap();
    eventually("subtitle attached", || async {
        let v = version(&app, &lib).await;
        (v["external_tracks"].as_array().unwrap().len() == 1).then_some(())
    })
    .await;
    std::fs::remove_file(&srt).unwrap();
    eventually("subtitle detached", || async {
        let v = version(&app, &lib).await;
        v["external_tracks"]
            .as_array()
            .unwrap()
            .is_empty()
            .then_some(())
    })
    .await;

    // a video deleted from the library is "missing" immediately, a deleted finding disappears from the queue
    std::fs::remove_file(lib.dir.join("Filmy").join("Druhy.Film.2021.mkv")).unwrap();
    std::fs::remove_file(lib.dir.join("Filmy").join("Film.2020.mkv")).unwrap();
    eventually("file missing", || async {
        let detail = app
            .get(&format!("/api/v1/items/{}", lib.item), Some(&lib.admin))
            .await;
        (detail.body["versions"][0]["status"] == "missing").then_some(())
    })
    .await;
    eventually("pending removed", || async {
        pending(&app, &lib.admin).await.is_empty().then_some(())
    })
    .await;

    // disabling the watcher on a root stops it
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/admin/roots/{}", lib.root),
            Some(&lib.admin),
            Some(json!({ "watch_enabled": false })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(app.state.watchers().watched().is_empty());
}

/// Next SSE message (`event` and `data`), skips keep-alive comments.
async fn next_sse(body: &mut Body) -> (String, Value) {
    let mut buf = String::new();
    loop {
        let frame = tokio::time::timeout(Duration::from_secs(5), body.frame())
            .await
            .expect("sse message in time")
            .expect("stream open")
            .unwrap();
        if let Ok(data) = frame.into_data() {
            buf.push_str(&String::from_utf8_lossy(&data));
        }
        while let Some(end) = buf.find("\n\n") {
            let message: String = buf.drain(..end + 2).collect();
            let mut event = String::new();
            let mut data = String::new();
            for line in message.lines() {
                if let Some(v) = line.strip_prefix("event:") {
                    event = v.trim().to_owned();
                } else if let Some(v) = line.strip_prefix("data:") {
                    data.push_str(v.trim());
                }
            }
            if !event.is_empty() {
                return (event, serde_json::from_str(&data).unwrap());
            }
        }
    }
}

async fn subscribe(app: &TestApp, token: &str) -> Body {
    let req = Request::builder()
        .uri("/api/v1/events")
        .header("authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    let res = app.router.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(
        res.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    res.into_body()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn events_stream_filters_by_role(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let res = app.get("/api/v1/events", None).await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);

    let mut admin_stream = subscribe(&app, &admin).await;
    let mut user_stream = subscribe(&app, &user).await;
    let job = Uuid::now_v7();
    let item = Uuid::now_v7();
    app.state.events().publish(
        None,
        EventPayload::JobProgress {
            job_id: job,
            job_kind: "gen_audio".into(),
            progress: 0.5,
        },
    );
    app.state
        .events()
        .publish(None, EventPayload::ItemUpdated { item_id: item });

    let (event, data) = next_sse(&mut admin_stream).await;
    assert_eq!(event, "job_progress");
    assert_eq!(data["job_id"], job.to_string());
    assert_eq!(data["progress"], 0.5);
    assert_eq!(next_sse(&mut admin_stream).await.0, "item_updated");
    // a regular user does not see jobs, but sees library changes
    let (event, data) = next_sse(&mut user_stream).await;
    assert_eq!(event, "item_updated");
    assert_eq!(data["item_id"], item.to_string());
    assert_eq!(data["version"], 1);
}
