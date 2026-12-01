//! External title IDs: TMDB and IMDb in columns, other providers in a table, outwardly one
//! list with links; editing via PATCH.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

fn ids(detail: &Value) -> Vec<(String, String, Value)> {
    detail["external_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["provider"].as_str().unwrap().to_owned(),
                e["id"].as_str().unwrap().to_owned(),
                e["url"].clone(),
            )
        })
        .collect()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn external_ids_of_any_provider(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "series", "title": "Breaking Bad" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let patch = |body: Value| {
        let (app, admin, item) = (&app, admin.clone(), item.clone());
        async move {
            app.call(
                Method::PATCH,
                &format!("/api/v1/admin/items/{item}"),
                Some(&admin),
                Some(body),
            )
            .await
        }
    };

    let res =
        patch(json!({ "external_ids": { "imdb": "tt0903747", "tvdb": "81189", "histra": "30" } }))
            .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await
        .body;
    assert_eq!(
        ids(&detail),
        vec![
            (
                "imdb".into(),
                "tt0903747".into(),
                json!("https://www.imdb.com/title/tt0903747/")
            ),
            ("histra".into(), "30".into(), Value::Null),
            (
                "tvdb".into(),
                "81189".into(),
                json!("https://thetvdb.com/dereferrer/series/81189")
            ),
        ]
    );
    assert_eq!(detail["imdb_id"], "tt0903747");

    // deletion, invalid values and TMDB only via a re-match
    assert_eq!(
        patch(json!({ "external_ids": { "tvdb": null } }))
            .await
            .status,
        StatusCode::OK
    );
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await
        .body;
    assert_eq!(ids(&detail).len(), 2);
    for bad in [
        json!({ "tmdb": "1396" }),
        json!({ "imdb": "1234" }),
        json!({ "Bad Provider": "1" }),
    ] {
        let res = patch(json!({ "external_ids": bad })).await;
        assert_eq!(
            res.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}: {}",
            res.raw
        );
    }
    // TMDB can be removed (a title that TMDB deleted), changed only via a re-match
    let res = patch(json!({ "external_ids": { "tmdb": null } })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await
        .body;
    assert!(detail["tmdb_id"].is_null(), "{detail}");
    assert!(!ids(&detail).iter().any(|i| i.0 == "tmdb"));
    // a regular user sees the IDs but must not edit them
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&user))
        .await
        .body;
    assert_eq!(ids(&detail).len(), 2);
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{item}"),
            Some(&user),
            Some(json!({ "external_ids": { "tvdb": "1" } })),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}
