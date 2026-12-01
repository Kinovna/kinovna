//! Scheduled tasks: overview, schedules, manual start, history, file check and cleanup.

mod common;

use std::time::Duration;

use axum::http::StatusCode;
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

async fn tasks(app: &TestApp, admin: &str) -> Vec<Value> {
    let res = app.get("/api/v1/admin/tasks", Some(admin)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body.as_array().unwrap().clone()
}

fn task<'a>(list: &'a [Value], id: &str) -> &'a Value {
    list.iter().find(|t| t["id"] == id).unwrap()
}

/// Starts a task and waits for it to finish; returns the last run.
async fn run(app: &TestApp, admin: &str, id: &str) -> Value {
    let res = app
        .post(
            &format!("/api/v1/admin/tasks/{id}/run"),
            Some(admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    for _ in 0..150 {
        let list = tasks(app, admin).await;
        let t = task(&list, id);
        if t["running"].is_null() && !t["last_run"].is_null() {
            return t["last_run"].clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("task {id} did not finish");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn schedules_and_manual_runs(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");

    let list = tasks(&app, &admin).await;
    let ids: Vec<&str> = list.iter().map(|t| t["id"].as_str().unwrap()).collect();
    assert_eq!(
        ids,
        [
            "scan_libraries",
            "identify_found",
            "refresh_metadata",
            "check_media",
            "cleanup",
            "update_plugins"
        ]
    );
    assert_eq!(task(&list, "scan_libraries")["schedule"], "");
    assert_eq!(task(&list, "identify_found")["schedule"], "0 0 6 * * *");
    let one = app
        .get("/api/v1/admin/tasks/identify_found", Some(&admin))
        .await;
    assert_eq!(one.status, StatusCode::OK, "{}", one.raw);
    assert_eq!(one.body["id"], "identify_found");
    assert_eq!(task(&list, "scan_libraries")["next_run"], Value::Null);
    assert_eq!(task(&list, "refresh_metadata")["schedule"], "0 0 4 * * *");
    assert!(task(&list, "refresh_metadata")["next_run"].is_string());

    // schedule: an invalid one is rejected, a valid one applies immediately
    let res = app
        .put(
            "/api/v1/admin/tasks/scan_libraries/schedule",
            Some(&admin),
            json!({ "schedule": "každý den" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    let res = app
        .put(
            "/api/v1/admin/tasks/scan_libraries/schedule",
            Some(&admin),
            json!({ "schedule": "0 15 2 * * *" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["schedule"], "0 15 2 * * *");
    assert!(res.body["next_run"].is_string());
    assert_eq!(
        app.post(
            "/api/v1/admin/tasks/neexistuje/run",
            Some(&admin),
            json!({})
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );

    // without roots a scanning task finishes with a message
    let last = run(&app, &admin, "scan_libraries").await;
    assert_eq!(last["result"]["key"], "no_folders", "{last}");
    assert_eq!(last["status"], "completed", "{last}");
    assert_eq!(last["trigger"], "manual");
    assert!(
        last["message"]
            .as_str()
            .unwrap()
            .contains("no storage folder")
    );

    // cleanup deletes old finished jobs
    sqlx::query(
        "INSERT INTO jobs (id, kind, payload, status, run_after, created_at, updated_at)
         VALUES (?, 'refresh_metadata', '{}', 'done', NOW(6), NOW(6) - INTERVAL 60 DAY, NOW(6) - INTERVAL 60 DAY)",
    )
    .bind(uuid::Uuid::now_v7())
    .execute(app.state.db())
    .await
    .unwrap();
    let last = run(&app, &admin, "cleanup").await;
    assert_eq!(last["result"]["jobs"], 1, "{last}");
    assert_eq!(last["status"], "completed", "{last}");
    assert!(
        last["message"].as_str().unwrap().starts_with("1 old jobs"),
        "{last}"
    );

    let history = app
        .get("/api/v1/admin/tasks/cleanup/history", Some(&admin))
        .await;
    assert_eq!(history.body.as_array().unwrap().len(), 1);

    // a regular user does not see jobs
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    assert_eq!(
        app.get("/api/v1/admin/tasks", Some(&user)).await.status,
        StatusCode::FORBIDDEN
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn media_check_and_library_scan(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(&dir).unwrap();
    generate_mkv(&dir.join("Film.2020.mkv"));
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy(), "scan_enabled": true }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();

    let last = run(&app, &admin, "scan_libraries").await;
    assert_eq!(last["status"], "completed", "{last}");
    assert!(
        last["message"].as_str().unwrap().contains("1 new files"),
        "{last}"
    );

    // adding to the library and a check: the file disappears from disk → missing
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

    let last = run(&app, &admin, "check_media").await;
    assert!(
        last["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{last}"))
            .contains("0 missing"),
        "{last}"
    );
    std::fs::remove_file(dir.join("Film.2020.mkv")).unwrap();
    let last = run(&app, &admin, "check_media").await;
    assert!(
        last["message"].as_str().unwrap().contains("1 missing"),
        "{last}"
    );
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    assert_eq!(
        detail.body["versions"][0]["status"], "missing",
        "{}",
        detail.raw
    );
}
