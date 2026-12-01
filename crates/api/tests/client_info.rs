//! Data for clients (Android, TV): image widths in `GET /setup` and genres for the library filter.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::json;
use sqlx::MySqlPool;

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn image_widths_and_genres(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let setup = app.get("/api/v1/setup", None).await;
    assert_eq!(
        setup.body["image_widths"],
        json!([200, 400, 800, 1280, 1920])
    );

    let admin = token(&app.setup_admin().await, "access_token");
    for (title, kind, genres) in [
        ("Vetřelec", "movie", json!(["Horor", "Sci-Fi"])),
        ("Duna", "movie", json!(["Sci-Fi", "Dobrodružný"])),
        ("Expanze", "series", json!(["Sci-Fi"])),
    ] {
        let id = app
            .post(
                "/api/v1/admin/items",
                Some(&admin),
                json!({ "kind": kind, "title": title }),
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
                Some(&admin),
                Some(json!({ "genres": genres })),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    }

    let all = app.get("/api/v1/genres", Some(&admin)).await;
    assert_eq!(all.status, StatusCode::OK, "{}", all.raw);
    assert_eq!(
        all.body,
        json!([
            { "name": "Sci-Fi", "count": 3 },
            { "name": "Dobrodružný", "count": 1 },
            { "name": "Horor", "count": 1 }
        ])
    );
    let movies = app
        .get("/api/v1/genres?kind=movie", Some(&admin))
        .await
        .body;
    assert_eq!(movies[0], json!({ "name": "Sci-Fi", "count": 2 }));
    // the value goes straight into the library filter
    let page = app
        .get("/api/v1/items?genre=Horor", Some(&admin))
        .await
        .body;
    assert_eq!(page["items"][0]["title"], "Vetřelec");
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
}

/// File name parsing to prefill search (adding from the File manager).
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn parse_name_for_adding(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let movie = app
        .get(
            "/api/v1/admin/parse-name?path=Downloads%2FDune.Part.Two.2024.1080p.WEB-DL.DDP5.1.Atmos.H.264-FLUX.mkv",
            Some(&admin),
        )
        .await;
    assert_eq!(movie.status, StatusCode::OK, "{}", movie.raw);
    assert_eq!(movie.body["title"], "Dune Part Two");
    assert_eq!(movie.body["year"], 2024);
    assert_eq!(movie.body["kind"], "movie");
    let episode = app
        .get(
            "/api/v1/admin/parse-name?path=Expanze%2FSeason%2001%2FThe.Expanse.S01E02.1080p.mkv",
            Some(&admin),
        )
        .await
        .body;
    assert_eq!(episode["kind"], "tv");
    assert_eq!(episode["season"], 1);
    assert_eq!(episode["episode"], 2);
    // nothing without add permission
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let res = app
        .get("/api/v1/admin/parse-name?path=x.mkv", Some(&user))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

/// Library sort direction (`order=asc|desc`); titles without a year always at the end.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn library_sort_direction(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    for (title, year) in [("Alfa", Some(1990)), ("Beta", Some(2000)), ("Gama", None)] {
        let res = app
            .post(
                "/api/v1/admin/items",
                Some(&admin),
                json!({ "kind": "movie", "title": title, "year": year }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    }
    let titles = |uri: &'static str| {
        let app = &app;
        let admin = admin.clone();
        async move {
            let page = app.get(uri, Some(&admin)).await.body;
            page["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["title"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(
        titles("/api/v1/items?sort=year").await,
        ["Beta", "Alfa", "Gama"]
    );
    assert_eq!(
        titles("/api/v1/items?sort=year&order=asc").await,
        ["Alfa", "Beta", "Gama"]
    );
    assert_eq!(titles("/api/v1/items").await, ["Alfa", "Beta", "Gama"]);
    assert_eq!(
        titles("/api/v1/items?order=desc").await,
        ["Gama", "Beta", "Alfa"]
    );
    let bad = app.get("/api/v1/items?order=up", Some(&admin)).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
}
