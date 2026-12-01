//! Titles taken over by a plugin from another server (Jellyfin…): overview and conversion to regular titles.

mod common;

use axum::http::StatusCode;
use common::{TestApp, token};
use serde_json::json;
use sqlx::MySqlPool;
use uuid::Uuid;

async fn title(
    pool: &MySqlPool,
    kind: &str,
    source: Option<&str>,
    tmdb: Option<i32>,
    imdb: Option<&str>,
) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_items (id, kind, title, tmdb_id, imdb_id, metadata_source, created_at, updated_at)
         VALUES (?, ?, 'Titul', ?, ?, ?, NOW(6), NOW(6))",
    )
    .bind(id)
    .bind(kind)
    .bind(tmdb)
    .bind(imdb)
    .bind(source)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn source_of(pool: &MySqlPool, id: Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT metadata_source FROM media_items WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn copied_titles_convert_to_regular_ones(pool: MySqlPool) {
    let app = TestApp::new(pool.clone()).await;
    let admin = token(&app.setup_admin().await, "access_token");

    let with_tmdb = title(&pool, "movie", Some("jellyfin"), Some(603), None).await;
    let series = title(
        &pool,
        "series",
        Some("jellyfin"),
        Some(1399),
        Some("tt0944947"),
    )
    .await;
    let only_imdb = title(&pool, "movie", Some("jellyfin"), None, Some("tt0133093")).await;
    let regular = title(&pool, "movie", None, Some(550), None).await;

    let copies = app.get("/api/v1/admin/metadata/copies", Some(&admin)).await;
    assert_eq!(copies.status, StatusCode::OK, "{}", copies.raw);
    assert_eq!(
        copies.body,
        json!([{ "source": "jellyfin", "name": "jellyfin", "movies": 2, "series": 1, "active": false }])
    );

    let res = app
        .post(
            "/api/v1/admin/metadata/copies/jellyfin/convert",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    // without the IMDb plugin the title stays with only the copies' IMDb ID
    assert_eq!(res.body["tmdb"], 2, "{}", res.raw);
    assert_eq!(res.body["imdb"], 0, "{}", res.raw);
    assert_eq!(res.body["kept"], 1, "{}", res.raw);
    assert_eq!(source_of(&pool, with_tmdb).await.as_deref(), Some("tmdb"));
    assert_eq!(source_of(&pool, series).await.as_deref(), Some("tmdb"));
    assert_eq!(
        source_of(&pool, only_imdb).await.as_deref(),
        Some("jellyfin")
    );
    assert_eq!(source_of(&pool, regular).await, None);

    // a metadata source (TMDB) or an unknown source cannot be converted
    for source in ["tmdb", "plex"] {
        let res = app
            .post(
                &format!("/api/v1/admin/metadata/copies/{source}/convert"),
                Some(&admin),
                json!({}),
            )
            .await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{source}: {}", res.raw);
    }
}
