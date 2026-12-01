//! Metadata in the user's language (cs, sk, en), manual completion of an item, image upload
//! and metadata refresh via the job queue.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn jpeg() -> Vec<u8> {
    let img = image::RgbImage::from_fn(20, 30, |x, y| {
        image::Rgb([(x * 8) as u8, (y * 4) as u8, 90])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

async fn mock(server: &MockServer, p: &str, lang: &str, body: Value) {
    Mock::given(method("GET"))
        .and(path(p.to_owned()))
        .and(query_param("language", lang))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(server)
        .await;
}

async fn tmdb() -> MockServer {
    let server = MockServer::start().await;
    let movie = |title: &str, overview: &str, genre: &str| {
        json!({ "title": title, "original_title": "Dune", "release_date": "2021-09-15",
                "overview": overview, "runtime": 155, "genres": [{ "name": genre }],
                "external_ids": { "imdb_id": "tt1160419" } })
    };
    mock(
        &server,
        "/3/movie/438631",
        "cs-CZ",
        movie("Duna", "Paul Atreides přijíždí na Arrakis.", "Sci-fi"),
    )
    .await;
    // the Slovak description is missing on TMDB → the Czech one is shown
    mock(
        &server,
        "/3/movie/438631",
        "sk-SK",
        movie("Duna", "", "Sci-fi"),
    )
    .await;
    mock(
        &server,
        "/3/movie/438631",
        "en-US",
        movie(
            "Dune",
            "Paul Atreides arrives on Arrakis.",
            "Science Fiction",
        ),
    )
    .await;

    let series = |name: &str, overview: &str| {
        json!({ "name": name, "original_name": "Bron", "first_air_date": "2011-09-21", "overview": overview,
                "genres": [], "seasons": [{ "season_number": 1 }] })
    };
    mock(
        &server,
        "/3/tv/1399",
        "cs-CZ",
        series("Most", "Švédsko-dánská krimi."),
    )
    .await;
    mock(
        &server,
        "/3/tv/1399",
        "sk-SK",
        series("Most", "Švédsko-dánska krimi."),
    )
    .await;
    mock(
        &server,
        "/3/tv/1399",
        "en-US",
        series("The Bridge", "Swedish-Danish crime drama."),
    )
    .await;
    let season = |name: &str, ep: &str| json!({ "name": name, "episodes": [{ "episode_number": 1, "name": ep, "overview": "" }] });
    mock(
        &server,
        "/3/tv/1399/season/1",
        "cs-CZ",
        season("Řada 1", "Mrtvá na hranici"),
    )
    .await;
    mock(
        &server,
        "/3/tv/1399/season/1",
        "sk-SK",
        season("Séria 1", "Mŕtva na hranici"),
    )
    .await;
    mock(
        &server,
        "/3/tv/1399/season/1",
        "en-US",
        season("Season 1", "Dead on the border"),
    )
    .await;
    server
}

async fn detail(app: &TestApp, token: &str, id: &str) -> Value {
    let res = app.get(&format!("/api/v1/items/{id}"), Some(token)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body
}

async fn set_language(app: &TestApp, token: &str, language: Value) -> StatusCode {
    app.put(
        "/api/v1/me/language",
        Some(token),
        json!({ "language": language }),
    )
    .await
    .status
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn metadata_follow_the_user_language(pool: MySqlPool) {
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = token(&app.setup_admin().await, "access_token");
    assert_eq!(app.get("/api/v1/setup", None).await.body["language"], "en");

    let res = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "tmdb_id": 438631 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let id = res.body["id"].as_str().unwrap().to_owned();

    // the server's default language is English
    let d = detail(&app, &admin, &id).await;
    assert_eq!(d["title"], "Dune");
    assert_eq!(d["overview"], "Paul Atreides arrives on Arrakis.");
    assert_eq!(d["genres"], json!(["Science Fiction"]));
    assert_eq!(d["translations"].as_array().unwrap().len(), 3);

    assert_eq!(
        set_language(&app, &admin, json!("cs")).await,
        StatusCode::OK
    );
    assert_eq!(
        app.get("/api/v1/me", Some(&admin)).await.body["language"],
        "cs"
    );
    let d = detail(&app, &admin, &id).await;
    assert_eq!(d["title"], "Duna");
    assert_eq!(d["overview"], "Paul Atreides přijíždí na Arrakis.");

    // Slovak without a description → Czech
    assert_eq!(
        set_language(&app, &admin, json!("sk")).await,
        StatusCode::OK
    );
    let d = detail(&app, &admin, &id).await;
    assert_eq!(d["overview"], "Paul Atreides přijíždí na Arrakis.");

    assert_eq!(
        set_language(&app, &admin, json!("de")).await,
        StatusCode::UNPROCESSABLE_ENTITY
    );

    // a manual Slovak description applies only to Slovak
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{id}"),
            Some(&admin),
            Some(json!({ "language": "sk", "overview": "Paul Atreides prichádza na Arrakis." })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["overview"], "Paul Atreides prichádza na Arrakis.");
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let d = detail(&app, &user, &id).await;
    assert_eq!(d["overview"], "Paul Atreides arrives on Arrakis.");
    assert_eq!(
        d["translations"],
        json!([]),
        "texts by language are visible only to the admin"
    );

    // lookup by name in any language
    let found = app.get("/api/v1/items?q=Duna", Some(&user)).await;
    assert_eq!(found.body["items"][0]["title"], "Dune", "{}", found.raw);

    // series: seasons and episodes in the user's language
    let res = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "series", "tmdb_id": 1399 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let series = res.body["id"].as_str().unwrap().to_owned();
    let seasons = app
        .get(&format!("/api/v1/items/{series}/children"), Some(&admin))
        .await
        .body;
    assert_eq!(seasons[0]["title"], "Séria 1");
    let season = seasons[0]["id"].as_str().unwrap();
    let episodes = app
        .get(&format!("/api/v1/items/{season}/children"), Some(&user))
        .await
        .body;
    assert_eq!(episodes[0]["title"], "Dead on the border");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn manual_item_can_be_completed_and_refreshed(pool: MySqlPool) {
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = token(&app.setup_admin().await, "access_token");

    // a manual series without TMDB with a manual episode
    let res = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "series", "title": "Most (ručně)" }),
        )
        .await;
    let series = res.body["id"].as_str().unwrap().to_owned();
    let res = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "season", "parent_id": series, "season_number": 1, "title": "1" }),
        )
        .await;
    assert!(res.status.is_success(), "{}", res.raw);
    let season = res.body["id"].as_str().unwrap().to_owned();

    // without TMDB the refresh is rejected
    let res = app
        .post(
            &format!("/api/v1/admin/items/{series}/refresh"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // manual completion of fields and a custom poster
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{series}"),
            Some(&admin),
            Some(json!({ "year": 2011, "runtime_minutes": 58, "genres": ["Krimi", " "], "imdb_id": "tt1733785",
                         "original_title": "Bron/Broen", "overview": "Ruční popis" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["genres"], json!(["Krimi"]));
    assert_eq!(res.body["imdb_id"], "tt1733785");
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{series}"),
            Some(&admin),
            Some(json!({ "imdb_id": "nesmysl" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = app
        .send_bytes(
            Method::PUT,
            &format!("/api/v1/admin/items/{series}/images/poster"),
            &admin,
            "image/jpeg",
            jpeg(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(res.body["images"]["poster"].is_string());
    // a season without its own cover takes the series cover
    let res = app
        .get(&format!("/api/v1/items/{season}"), Some(&admin))
        .await;
    assert!(res.body["images"]["poster"].is_string(), "{}", res.raw);
    let res = app
        .send_bytes(
            Method::PUT,
            &format!("/api/v1/admin/items/{series}/images/poster"),
            &admin,
            "image/jpeg",
            b"nic".to_vec(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // later matching to TMDB: the manual season 1 is merged, episodes are added
    let res = app
        .put(
            &format!("/api/v1/admin/items/{series}/match"),
            Some(&admin),
            json!({ "tmdb_id": 1399 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["title"], "The Bridge");
    let seasons = app
        .get(&format!("/api/v1/items/{series}/children"), Some(&admin))
        .await
        .body;
    assert_eq!(seasons.as_array().unwrap().len(), 1, "{seasons}");

    // refresh via the job queue
    let res = app
        .post(
            &format!("/api/v1/admin/items/{series}/refresh"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    let job = res.body["job_id"].as_str().unwrap().to_owned();
    // the same refresh is not enqueued twice
    let again = app
        .post(
            &format!("/api/v1/admin/items/{series}/refresh"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(again.body["job_id"], Value::Null);
    assert!(
        kinovna_api::services::jobs::process_next(&app.state)
            .await
            .unwrap()
    );
    let jobs = app.get("/api/v1/admin/jobs", Some(&admin)).await.body;
    let done = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["id"] == job.as_str())
        .unwrap();
    assert_eq!(done["status"], "done", "{done}");
    assert!(
        !kinovna_api::services::jobs::process_next(&app.state)
            .await
            .unwrap()
    );

    let res = app
        .post("/api/v1/admin/metadata/refresh", Some(&admin), json!({}))
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED);
    assert_eq!(res.body["queued"], 1);
}
