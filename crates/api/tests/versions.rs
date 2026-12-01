//! User version choice: a remembered version for "Play", returning to automatic selection.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// A movie with two versions with the given labels. Returns the item ID and version IDs.
async fn film_with_versions(
    app: &TestApp,
    admin: &str,
    labels: [&str; 2],
) -> (String, Vec<String>) {
    let dir = app.dir.path().join("media").join("Verze");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["Film.Kino.mkv", "Film.Rezie.mkv"] {
        generate_mkv(&dir.join(name));
    }
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(admin),
            json!({ "name": "Verze", "path": dir.to_string_lossy() }),
        )
        .await
        .body["id"]
        .clone();
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(admin),
            json!({ "kind": "movie", "title": "Film" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (file, label) in [("Film.Kino.mkv", labels[0]), ("Film.Rezie.mkv", labels[1])] {
        let previews = app
            .post(
                &format!("/api/v1/admin/items/{item}/sources/analyze"),
                Some(admin),
                json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": file }] }),
            )
            .await;
        let res = app
            .post(
                &format!("/api/v1/admin/items/{item}/sources/commit"),
                Some(admin),
                json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"], "label": label }] }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    }
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(admin))
        .await
        .body;
    let versions = detail["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap().to_owned())
        .collect();
    (item, versions)
}

async fn plan_file(app: &TestApp, token: &str, item: &str) -> String {
    let plan = app
        .post(
            "/api/v1/playback/plan",
            Some(token),
            json!({ "media_item_id": item }),
        )
        .await;
    assert_eq!(plan.status, StatusCode::OK, "{}", plan.raw);
    plan.body["media_file_id"].as_str().unwrap().to_owned()
}

async fn prefer(app: &TestApp, token: &str, item: &str, file: Value) -> StatusCode {
    app.call(
        Method::PUT,
        &format!("/api/v1/items/{item}/preferred-version"),
        Some(token),
        Some(json!({ "media_file_id": file })),
    )
    .await
    .status
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn chosen_version_is_remembered_per_user(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let (item, versions) = film_with_versions(&app, &admin, ["Kino", "Režisérská"]).await;
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let detail = |token: String| {
        let app = &app;
        let item = item.clone();
        async move {
            app.get(&format!("/api/v1/items/{item}"), Some(&token))
                .await
                .body
        }
    };

    // without a choice automatic (identical versions → the first)
    let auto = plan_file(&app, &user, &item).await;
    assert!(detail(user.clone()).await["preferred_version_id"].is_null());

    // the chosen version applies to "Play" and to the detail
    let other = versions.iter().find(|v| **v != auto).unwrap().clone();
    assert_eq!(
        prefer(&app, &user, &item, json!(other)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(plan_file(&app, &user, &item).await, other);
    assert_eq!(
        detail(user.clone()).await["preferred_version_id"],
        json!(other)
    );
    // an explicitly chosen version in the request takes precedence
    let explicit = app
        .post(
            "/api/v1/playback/plan",
            Some(&user),
            json!({ "media_item_id": item, "media_file_id": auto }),
        )
        .await;
    assert_eq!(explicit.body["media_file_id"], json!(auto));

    // the choice is only for this user
    assert_eq!(plan_file(&app, &admin, &item).await, auto);

    // back to automatic selection
    assert_eq!(
        prefer(&app, &user, &item, Value::Null).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(plan_file(&app, &user, &item).await, auto);
    assert!(detail(user.clone()).await["preferred_version_id"].is_null());

    // another's file rejected
    let unknown = uuid::Uuid::now_v7().to_string();
    assert_eq!(
        prefer(&app, &user, &item, json!(unknown)).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );
}

/// Two versions with the same label (e.g. local and external 1080p): exactly the selected one is chosen.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn same_label_versions_are_told_apart(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let (item, versions) = film_with_versions(&app, &admin, ["1080p", "1080p"]).await;
    let auto = plan_file(&app, &admin, &item).await;
    let other = versions.iter().find(|v| **v != auto).unwrap().clone();

    assert_eq!(
        prefer(&app, &admin, &item, json!(other)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(plan_file(&app, &admin, &item).await, other);
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await
        .body;
    assert_eq!(detail["preferred_version_id"], json!(other));
    // and back to the first one
    assert_eq!(
        prefer(&app, &admin, &item, json!(auto)).await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(plan_file(&app, &admin, &item).await, auto);
}

/// Player profile in the request (Chromecast): a plan by it, media with CORS for another origin.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn plan_for_cast_profile(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let (item, _) = film_with_versions(&app, &admin, ["Kino", "Režisérská"]).await;
    let device = app.get("/api/v1/me", Some(&admin)).await.body["device_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut cast = app
        .get(
            &format!("/api/v1/devices/{device}/capabilities"),
            Some(&admin),
        )
        .await
        .body["profile"]
        .clone();
    // a receiver without direct play: HLS only
    cast["delivery"] = json!({ "direct": false, "hls": true });
    let plan = app
        .post(
            "/api/v1/playback/plan",
            Some(&admin),
            json!({ "media_item_id": item, "capabilities": cast }),
        )
        .await;
    assert_eq!(plan.status, StatusCode::OK, "{}", plan.raw);
    assert_ne!(plan.body["method"], "direct", "{}", plan.raw);
    let url = plan.body["url"].as_str().unwrap().to_owned();
    let (status, headers, _) = app
        .raw(Method::GET, &url, &[("origin", "https://www.gstatic.com")])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["access-control-allow-origin"], "*");
    // the device profile stayed unchanged (the profile in the request is not stored)
    let stored = app
        .get(
            &format!("/api/v1/devices/{device}/capabilities"),
            Some(&admin),
        )
        .await
        .body;
    assert_ne!(stored["profile"]["delivery"]["direct"], false, "{stored}");
    // an invalid profile is rejected
    let res = app
        .post(
            "/api/v1/playback/plan",
            Some(&admin),
            json!({ "media_item_id": item, "capabilities": { "player": "x" } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
}
