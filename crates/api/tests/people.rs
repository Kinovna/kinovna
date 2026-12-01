//! People from TMDB: cast and creators in the title detail, the person page (details and biography
//! are downloaded once and kept in the DB), a photo in the cache and a library filter by person.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::json;
use sqlx::MySqlPool;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn jpeg() -> Vec<u8> {
    let img = image::RgbImage::from_fn(60, 90, |x, y| {
        image::Rgb([(x * 4) as u8, (y * 2) as u8, 120])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
    out.into_inner()
}

async fn tmdb() -> MockServer {
    let server = MockServer::start().await;
    let get = |p: &str| Mock::given(method("GET")).and(path(p.to_owned()));
    get("/3/movie/438631")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Duna", "original_title": "Dune", "release_date": "2021-09-15",
            "credits": {
                "cast": [
                    { "id": 1190668, "name": "Timothée Chalamet", "character": "Paul Atreides", "order": 0, "profile_path": "/tim.jpg" },
                    { "id": 505710, "name": "Zendaya", "character": "Chani", "order": 1, "profile_path": null }
                ],
                "crew": [
                    { "id": 137427, "name": "Denis Villeneuve", "job": "Director", "profile_path": "/denis.jpg" },
                    { "id": 137427, "name": "Denis Villeneuve", "job": "Screenplay", "profile_path": "/denis.jpg" },
                    { "id": 9999, "name": "Někdo Jiný", "job": "Gaffer", "profile_path": null }
                ]
            }
        })))
        .mount(&server)
        .await;
    // person details: only once (then the cache in the DB)
    get("/3/person/1190668")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": 1190668, "name": "Timothée Chalamet", "biography": "Americký herec.",
            "birthday": "1995-12-27", "deathday": null, "place_of_birth": "New York City, USA",
            "known_for_department": "Acting", "profile_path": "/tim.jpg", "imdb_id": "nm3154303"
        })))
        .expect(1)
        .mount(&server)
        .await;
    // photo: downloaded once, then from disk
    get("/img/tim.jpg")
        .respond_with(ResponseTemplate::new(200).set_body_bytes(jpeg()))
        .expect(1)
        .mount(&server)
        .await;
    server
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn cast_crew_and_person_page(pool: MySqlPool) {
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let movie = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "tmdb_id": 438631 }),
        )
        .await;
    assert_eq!(movie.status, StatusCode::CREATED, "{}", movie.raw);
    let id = movie.body["id"].as_str().unwrap().to_owned();

    // detail: actors in order with roles, creators only selected jobs
    let detail = app
        .get(&format!("/api/v1/items/{id}"), Some(&admin))
        .await
        .body;
    let cast = detail["cast"].as_array().unwrap();
    assert_eq!(cast.len(), 2, "{detail}");
    assert_eq!(cast[0]["name"], "Timothée Chalamet");
    assert_eq!(cast[0]["character"], "Paul Atreides");
    assert!(cast[0]["image"].as_str().unwrap().contains("/people/"));
    assert!(cast[1]["image"].is_null(), "no photo");
    let jobs: Vec<&str> = detail["crew"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["job"].as_str().unwrap())
        .collect();
    assert_eq!(jobs, vec!["Director", "Screenplay"], "Gaffer is not stored");
    let person = cast[0]["person_id"].as_str().unwrap().to_owned();
    let director = detail["crew"][0]["person_id"].as_str().unwrap().to_owned();
    assert_eq!(
        detail["crew"][1]["person_id"],
        json!(director),
        "the same person, two jobs"
    );

    // person page: details from TMDB and their titles
    let page = app
        .get(&format!("/api/v1/people/{person}"), Some(&admin))
        .await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.raw);
    assert_eq!(page.body["biography"], "Americký herec.");
    assert_eq!(page.body["birthday"], "1995-12-27");
    assert_eq!(page.body["place_of_birth"], "New York City, USA");
    assert_eq!(page.body["tmdb_id"], "1190668");
    assert_eq!(page.body["credits"][0]["item"]["id"], json!(id));
    assert_eq!(
        page.body["credits"][0]["roles"][0]["character"],
        "Paul Atreides"
    );
    // the second time from the cache (the TMDB mock expects only one call)
    let again = app
        .get(&format!("/api/v1/people/{person}"), Some(&admin))
        .await;
    assert_eq!(again.body["biography"], "Americký herec.");

    // photo via a signed URL, the second time from disk
    let image = cast[0]["image"].as_str().unwrap().to_owned();
    for _ in 0..2 {
        let (status, headers, body) = app.raw(Method::GET, &format!("{image}&w=200"), &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["content-type"], "image/webp");
        assert!(!body.is_empty());
    }
    let (status, _, _) = app
        .raw(Method::GET, &format!("/api/v1/people/{person}/image"), &[])
        .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "nothing without a signature and sign-in"
    );

    // library filter by person
    let page = app
        .get(&format!("/api/v1/items?person={director}"), Some(&admin))
        .await
        .body;
    assert_eq!(page["items"][0]["id"], json!(id));
    let none = app
        .get(
            &format!("/api/v1/items?person={}", uuid::Uuid::now_v7()),
            Some(&admin),
        )
        .await
        .body;
    assert_eq!(none["items"], json!([]));
}
