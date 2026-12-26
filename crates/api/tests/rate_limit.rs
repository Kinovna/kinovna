//! Limit of library pages per user: the exception of one user, no limit, and the general setting.

mod common;

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use common::{TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use tower::ServiceExt;

/// Statuses of `n` library pages requested one after another.
async fn pages(app: &TestApp, token: &str, n: usize) -> Vec<StatusCode> {
    let mut out = Vec::new();
    for _ in 0..n {
        out.push(app.get("/api/v1/items", Some(token)).await.status);
    }
    out
}

async fn set_limit(app: &TestApp, admin: &str, user: &str, limit: Value) {
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{user}"),
            Some(admin),
            Some(json!({ "list_rate_limit": limit })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["list_rate_limit"], limit);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn library_pages_are_limited_per_user(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let user = app.create_user(&admin, "walker").await;
    let walker = token(&user, "access_token");
    let id = user["user"]["id"].as_str().unwrap().to_owned();
    let (ok, limited) = (StatusCode::OK, StatusCode::TOO_MANY_REQUESTS);

    // the general limit lets a normal client through
    assert_eq!(pages(&app, &walker, 5).await, vec![ok; 5]);

    // 2 per minute: the next page would wait 30 s or more, which is over the longest wait
    set_limit(&app, &admin, &id, json!(2)).await;
    assert_eq!(pages(&app, &walker, 4).await.last(), Some(&limited));
    // only library pages are limited, and only of this user
    let me = app.get("/api/v1/me", Some(&walker)).await;
    assert_eq!(me.status, ok, "{}", me.raw);
    assert_eq!(pages(&app, &admin, 3).await, vec![ok; 3]);

    // a plugin on the server (Jellyfin API) reads the whole library for its clients: not limited, unlike a
    // client behind a proxy on the same machine
    let from = async |peer: &str, forwarded: bool| {
        let mut req =
            Request::get("/api/v1/items").header("authorization", format!("Bearer {walker}"));
        if forwarded {
            req = req.header("x-forwarded-for", "203.0.113.7");
        }
        let mut req = req.body(Body::empty()).unwrap();
        let peer: SocketAddr = peer.parse().unwrap();
        req.extensions_mut().insert(ConnectInfo(peer));
        app.router.clone().oneshot(req).await.unwrap().status()
    };
    for _ in 0..100 {
        assert_eq!(from("127.0.0.1:50000", false).await, ok);
    }
    assert_eq!(from("[::ffff:127.0.0.1]:50000", false).await, ok);
    assert_eq!(from("127.0.0.1:50000", true).await, limited);
    assert_eq!(from("192.168.1.20:50000", false).await, limited);

    // 0 = no limit; another edit of the user keeps the exception
    set_limit(&app, &admin, &id, json!(0)).await;
    assert_eq!(pages(&app, &walker, 5).await, vec![ok; 5]);
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{id}"),
            Some(&admin),
            Some(json!({ "disabled": false })),
        )
        .await;
    assert_eq!(res.body["list_rate_limit"], 0, "{}", res.raw);
    set_limit(&app, &admin, &id, Value::Null).await;
}

/// Changing titles are refreshed every night, the others once a week.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn metadata_refresh_is_spread_over_the_week(pool: MySqlPool) {
    let insert = async |year: &str, created: i64, updated: i64, kind: &str, locked: bool| {
        let id = uuid::Uuid::new_v4();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO media_items (id, kind, title, sort_title, year, tmdb_id, metadata_locked, created_at, updated_at)
             VALUES (?, '{kind}', 't', 't', {year}, 1, {locked},
               UTC_TIMESTAMP() - INTERVAL {created} DAY, UTC_TIMESTAMP() - INTERVAL {updated} DAY)"
        )))
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
        id
    };
    let new = insert("YEAR(UTC_DATE())", 400, 1, "movie", false).await;
    let no_year = insert("NULL", 400, 1, "movie", false).await;
    let added = insert("1999", 3, 1, "movie", false).await;
    let missed = insert("1999", 400, 9, "movie", false).await;
    let airing = insert("1999", 400, 1, "series", false).await;
    let season = insert("NULL", 400, 1, "season", false).await;
    let episode = insert("NULL", 400, 1, "episode", false).await;
    for (child, parent) in [(season, airing), (episode, season)] {
        sqlx::query("UPDATE media_items SET parent_id = ?, air_date = UTC_DATE() - INTERVAL 5 DAY WHERE id = ?")
            .bind(parent)
            .bind(child)
            .execute(&pool)
            .await
            .unwrap();
    }
    // old titles refreshed yesterday, half of them locked (their `updated_at` does not move)
    let mut old = Vec::new();
    for i in 0..140 {
        old.push(
            insert(
                "1999",
                400,
                if i % 2 == 0 { 1 } else { 300 },
                "movie",
                i % 2 == 1,
            )
            .await,
        );
    }
    let due = kinovna_db::items::due_for_refresh(&pool, 7).await.unwrap();
    for id in [new, no_year, added, missed, airing] {
        assert!(due.contains(&id));
    }
    assert!(!due.contains(&season) && !due.contains(&episode));
    let tonight = old.iter().filter(|id| due.contains(id)).count();
    assert!((5..=45).contains(&tonight), "about 20 of 140: {tonight}");
    assert_eq!(due.len(), 5 + tonight, "each title once");
    // 1 day = everything every night
    let all = kinovna_db::items::due_for_refresh(&pool, 1).await.unwrap();
    assert_eq!(all.len(), 5 + old.len());
}

/// A movie with a file record only: enough for a playback plan decision.
async fn movie(app: &TestApp) -> uuid::Uuid {
    let (item, file) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
    let db = app.state.db();
    sqlx::query(
        "INSERT INTO media_items (id, kind, title, sort_title, created_at, updated_at)
         VALUES (?, 'movie', 'Film', 'film', NOW(6), NOW(6))",
    )
    .bind(item)
    .execute(db)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO media_files (id, media_item_id, source_kind, url, delivery_mode, status, added_at, container, duration_ms, probe, analyzed_at,
           hdr_formats, audio_languages, subtitle_languages, chapters_count)
         VALUES (?, ?, 'http', 'https://example.com/a.mp4', 'proxy', 'ok', NOW(6), 'mp4', 600000, '{}', NOW(6), '', '[]', '[]', 0)",
    )
    .bind(file)
    .bind(item)
    .execute(db)
    .await
    .unwrap();
    item
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn videos_at_once_are_limited_per_account(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin_login = app.setup_admin().await;
    let admin = token(&admin_login, "access_token");
    let film = movie(&app).await;
    let user = app.create_user(&admin, "family").await;
    let id = user["user"]["id"].as_str().unwrap().to_owned();
    // every sign-in is another device
    let mut devices = vec![token(&user, "access_token")];
    for _ in 0..4 {
        let login = app.login("family", "heslo-uzivatele").await;
        devices.push(token(&login.body, "access_token"));
    }
    let plan = async |token: &str| {
        app.post(
            "/api/v1/playback/plan",
            Some(token),
            json!({ "media_item_id": film }),
        )
        .await
    };
    let report = async |token: &str, event: &str| {
        let res = app
            .put(
                "/api/v1/playback/progress",
                Some(token),
                json!({ "media_item_id": film, "position_ms": 60000, "event": event }),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    };
    let (ok, conflict) = (StatusCode::OK, StatusCode::CONFLICT);

    // by default three videos at once, the fourth is refused with a text for the viewer
    for d in &devices[..3] {
        let res = plan(d).await;
        assert_eq!(res.status, ok, "{}", res.raw);
        report(d, "start").await;
    }
    let res = plan(&devices[3]).await;
    assert_eq!(res.status, conflict, "{}", res.raw);
    assert_eq!(res.body["code"], "stream_limit");
    assert!(res.body["detail"].as_str().unwrap().contains("(3)"));

    // the next episode, another version or a restart on a playing device is never blocked
    for _ in 0..5 {
        assert_eq!(plan(&devices[0]).await.status, ok);
        report(&devices[0], "progress").await;
    }
    // other users are not affected
    assert_eq!(plan(&admin).await.status, ok);

    // stopping one frees the place right away
    report(&devices[1], "stop").await;
    assert_eq!(plan(&devices[3]).await.status, ok);
    assert_eq!(plan(&devices[4]).await.status, conflict);

    // exception of the user: more, unlimited, and back to the general limit
    let set = async |max: Value| {
        let res = app
            .call(
                Method::PATCH,
                &format!("/api/v1/admin/users/{id}"),
                Some(&admin),
                Some(json!({ "max_streams": max })),
            )
            .await;
        assert_eq!(res.body["max_streams"], max, "{}", res.raw);
    };
    set(json!(4)).await;
    assert_eq!(plan(&devices[4]).await.status, ok);
    set(json!(0)).await;
    assert_eq!(plan(&devices[1]).await.status, ok);
    set(Value::Null).await;
    assert_eq!(plan(&devices[1]).await.status, conflict, "five play now");

    // switching to another profile of the account does not bypass the limit
    set(json!(1)).await;
    for d in &devices[1..] {
        report(d, "stop").await;
    }
    let profile = app
        .post(
            "/api/v1/profiles",
            Some(&devices[4]),
            json!({ "name": "Děti" }),
        )
        .await;
    assert_eq!(profile.status, StatusCode::CREATED, "{}", profile.raw);
    let switched = app
        .post(
            &format!(
                "/api/v1/profiles/{}/switch",
                profile.body["id"].as_str().unwrap()
            ),
            Some(&devices[4]),
            json!({}),
        )
        .await;
    let kids = token(&switched.body, "access_token");
    assert_eq!(plan(&kids).await.status, conflict);
    report(&devices[0], "stop").await;
    assert_eq!(plan(&kids).await.status, ok);
}
