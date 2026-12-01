//! A user's custom home page layout and the server overview in administration.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

fn ids(blocks: &Value) -> Vec<String> {
    blocks
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap().to_owned())
        .collect()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn home_layout_and_overview(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let mut movie = String::new();
    for (kind, title) in [("movie", "Duna"), ("series", "Expanze")] {
        let res = app
            .post(
                "/api/v1/admin/items",
                Some(&admin),
                json!({ "kind": kind, "title": title }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
        if kind == "movie" {
            movie = res.body["id"].as_str().unwrap().to_owned();
        }
    }
    // a movie in progress → the "Continue" row and "currently watching" in the overview
    let res = app
        .put(
            "/api/v1/playback/progress",
            Some(&admin),
            json!({ "media_item_id": movie, "position_ms": 600_000, "duration_ms": 6_000_000, "event": "progress" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // default layout
    let layout = app.get("/api/v1/me/home-layout", Some(&admin)).await;
    assert_eq!(layout.status, StatusCode::OK, "{}", layout.raw);
    let default = ids(&layout.body);
    assert!(default.len() >= 2, "{}", layout.raw);
    assert!(layout.body[0]["title"].is_string());
    let home = app.get("/api/v1/home", Some(&admin)).await.body;
    assert_eq!(ids(&home["blocks"]), default);

    // reversed order and a hidden first block
    let mut reversed = default.clone();
    reversed.reverse();
    let hidden = reversed[0].clone();
    let res = app
        .put(
            "/api/v1/me/home-layout",
            Some(&admin),
            json!({ "order": reversed, "hidden": [hidden] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let home = app.get("/api/v1/home", Some(&admin)).await.body;
    assert_eq!(ids(&home["blocks"]), reversed[1..].to_vec());
    let layout = app.get("/api/v1/me/home-layout", Some(&admin)).await.body;
    assert_eq!(ids(&layout), reversed, "the setting also shows hidden ones");
    assert_eq!(layout[0]["hidden"], true);

    // the layout is only for this user
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let theirs = app.get("/api/v1/me/home-layout", Some(&user)).await.body;
    assert!(
        theirs
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["hidden"] == false)
    );

    // an empty layout = default
    let res = app
        .put(
            "/api/v1/me/home-layout",
            Some(&admin),
            json!({ "order": [], "hidden": [] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let home = app.get("/api/v1/home", Some(&admin)).await.body;
    assert_eq!(ids(&home["blocks"]), default);
    let res = app
        .put(
            "/api/v1/me/home-layout",
            Some(&admin),
            json!({ "order": [""] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // server overview
    let overview = app.get("/api/v1/admin/overview", Some(&admin)).await;
    assert_eq!(overview.status, StatusCode::OK, "{}", overview.raw);
    let o = &overview.body;
    assert_eq!(o["library"]["movies"], 1);
    assert_eq!(o["library"]["series"], 1);
    assert_eq!(o["users"], 2);
    assert_eq!(o["active_users_week"], 1);
    assert_eq!(o["now_playing"][0]["item"]["id"], json!(movie));
    assert_eq!(o["now_playing"][0]["delivery"], "direct");
    assert_eq!(o["recently_added"].as_array().unwrap().len(), 2);
    let res = app
        .call(Method::GET, "/api/v1/admin/overview", Some(&user), None)
        .await;
    assert_eq!(
        res.status,
        StatusCode::FORBIDDEN,
        "a regular user does not see the overview"
    );

    // notification details: a failed refresh with a title and a reason
    let job_id = uuid::Uuid::now_v7();
    let now = time::OffsetDateTime::now_utc();
    sqlx::query(
        "INSERT INTO jobs (id, kind, payload, status, attempts, max_attempts, run_after, error, created_at, updated_at)
         VALUES (?, 'refresh_metadata', ?, 'failed', 1, 5, ?, 'tmdb 1 no longer has this title', ?, ?)",
    )
    .bind(job_id)
    .bind(json!({ "item_id": movie }).to_string())
    .bind(now)
    .bind(now)
    .bind(now)
    .execute(app.state.db())
    .await
    .unwrap();
    let attention = app
        .get("/api/v1/admin/overview/attention", Some(&admin))
        .await;
    assert_eq!(attention.status, StatusCode::OK, "{}", attention.raw);
    let failed = &attention.body["failed_jobs"][0];
    assert_eq!(failed["kind"], "refresh_metadata");
    assert_eq!(failed["item"]["title"], "Duna");
    assert!(failed["error"].as_str().unwrap().contains("no longer"));
    assert_eq!(attention.body["unavailable_files"], json!([]));
    assert_eq!(
        app.get("/api/v1/admin/overview", Some(&admin)).await.body["failed_jobs_day"],
        1
    );
    let res = app
        .call(
            Method::GET,
            "/api/v1/admin/overview/attention",
            Some(&user),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // a storage manager without the overview: missing files (from the storage card) yes, failed jobs no
    let res = app
        .post(
            "/api/v1/admin/roles",
            Some(&admin),
            json!({ "name": "Operátor", "permissions": ["storage.manage", "library.delete"] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let role = res.body["key"].as_str().unwrap().to_owned();
    let tokens = app.create_user(&admin, "operator").await;
    let operator = tokens["access_token"].as_str().unwrap().to_owned();
    let operator_id = tokens["user"]["id"].as_str().unwrap().to_owned();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{operator_id}"),
            Some(&admin),
            Some(json!({ "role": role })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let res = app
        .get("/api/v1/admin/overview/attention", Some(&operator))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(
        res.body["failed_jobs"],
        json!([]),
        "jobs only with the overview"
    );
    assert_eq!(res.body["unavailable_files"], json!([]));
}
