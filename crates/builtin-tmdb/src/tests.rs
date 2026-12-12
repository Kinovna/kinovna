//! TMDB against a mock server (server specification 5.23: tests use `wiremock` with recorded responses).

use std::collections::HashMap;

use serde_json::json;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

struct Settings(HashMap<&'static str, serde_json::Value>);

impl SettingsView for Settings {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.0.get(key).cloned()
    }
}

fn settings(token: &str) -> Arc<Settings> {
    Arc::new(Settings(HashMap::from([
        (keys::TMDB_TOKEN, json!(token)),
        (keys::TMDB_LANGUAGE, json!("cs-CZ")),
        (keys::TMDB_FALLBACK_LANGUAGE, json!("en-US")),
    ])))
}

async fn provider(server: &MockServer) -> TmdbProvider {
    TmdbProvider::new(settings("tok"), server.uri())
        .with_image_base(format!("{}/img", server.uri()))
}

fn cs() -> Lang {
    Lang("cs-CZ".into())
}

#[tokio::test]
async fn search_movies_with_year() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/3/search/movie"))
        .and(header("authorization", "Bearer tok"))
        .and(query_param("query", "duna"))
        .and(query_param("year", "2021"))
        .and(query_param("language", "cs-CZ"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": 438631, "title": "Duna", "original_title": "Dune", "release_date": "2021-09-15",
              "overview": "Paul Atreides…", "poster_path": "/p.jpg" }
        ] })),
        )
        .mount(&server)
        .await;
    let q = SearchQuery {
        query: "duna".into(),
        kind: ItemKind::Movie,
        year: Some(2021),
        lang: cs(),
    };
    let results = provider(&server).await.search(&q).await.unwrap();
    assert_eq!(results.len(), 1);
    let r = &results[0];
    assert_eq!(
        (r.title.as_str(), r.original_title.as_deref(), r.year),
        ("Duna", Some("Dune"), Some(2021))
    );
    assert_eq!(r.external_id.id, "438631");
    assert_eq!(
        r.poster_url.as_deref(),
        Some(format!("{}/img/p.jpg", server.uri()).as_str())
    );
}

#[tokio::test]
async fn japanese_animation_gets_anime_genre() {
    let server = MockServer::start().await;
    for (id, language) in [("1", "ja"), ("2", "en")] {
        Mock::given(path(format!("/3/movie/{id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "title": "Title", "overview": "Overview", "original_language": language,
                "genres": [{ "id": 16, "name": "Animace" }, { "id": 14, "name": "Fantasy" }]
            })))
            .mount(&server)
            .await;
    }
    let tmdb = provider(&server).await;
    let genres = |id: &str| {
        let id = ExternalId {
            provider: "tmdb".into(),
            kind: ItemKind::Movie,
            id: id.into(),
        };
        let tmdb = &tmdb;
        async move { tmdb.fetch(&id, &cs()).await.unwrap().genres }
    };
    assert_eq!(genres("1").await, ["Animace", "Fantasy", "Anime"]);
    assert_eq!(genres("2").await, ["Animace", "Fantasy"]);
}

#[tokio::test]
async fn movie_overview_falls_back_to_english() {
    let server = MockServer::start().await;
    Mock::given(path("/3/movie/1"))
        .and(query_param("language", "cs-CZ"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Duna", "original_title": "Dune", "release_date": "2021-09-15", "overview": "",
            "runtime": 155, "genres": [{ "name": "Sci-Fi" }], "external_ids": { "imdb_id": "tt1160419" },
            "images": { "posters": [{ "file_path": "/cs.jpg", "width": 2000, "height": 3000, "iso_639_1": "cs" }],
                        "backdrops": [{ "file_path": "/b.jpg", "width": 3840, "height": 2160, "iso_639_1": null }] }
        })))
        .mount(&server)
        .await;
    Mock::given(path("/3/movie/1"))
        .and(query_param("language", "en-US"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Dune", "overview": "Paul Atreides, a brilliant young man…"
        })))
        .mount(&server)
        .await;
    let tmdb = provider(&server).await;
    let id = ExternalId {
        provider: "tmdb".into(),
        kind: ItemKind::Movie,
        id: "1".into(),
    };
    let m = tmdb.fetch(&id, &cs()).await.unwrap();
    assert_eq!(m.title, "Duna");
    assert_eq!(
        m.overview.as_deref(),
        Some("Paul Atreides, a brilliant young man…")
    );
    assert_eq!((m.year, m.runtime_minutes), (Some(2021), Some(155)));
    assert_eq!(m.genres, ["Sci-Fi"]);
    assert_eq!(m.other_ids[0].id, "tt1160419");
    assert!(m.seasons.is_empty());

    let images = tmdb.images(&id).await.unwrap();
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].kind, ImageKind::Poster);
    assert_eq!(images[0].lang.as_ref().map(Lang::as_str), Some("cs"));
}

#[tokio::test]
async fn series_with_seasons_and_episodes() {
    let server = MockServer::start().await;
    Mock::given(path("/3/tv/42"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Most!", "original_name": "Most!", "first_air_date": "2019-01-07", "overview": "Seriál",
            "episode_run_time": [50], "seasons": [{ "season_number": 0 }, { "season_number": 1 }]
        })))
        .mount(&server)
        .await;
    Mock::given(path("/3/tv/42/season/0"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "name": "Speciály", "episodes": [] })),
        )
        .mount(&server)
        .await;
    Mock::given(path("/3/tv/42/season/1"))
        .and(query_param("language", "cs-CZ"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Série 1", "poster_path": "/s1.jpg", "episodes": [
                { "episode_number": 1, "name": "Mrtvej", "overview": "Popis", "runtime": 52, "air_date": "2019-01-07" },
                { "episode_number": 2, "name": "", "overview": "" }
            ]
        })))
        .mount(&server)
        .await;
    Mock::given(path("/3/tv/42/season/1"))
        .and(query_param("language", "en-US"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "episodes": [{ "episode_number": 2, "name": "Episode 2", "overview": "English overview" }]
        })))
        .mount(&server)
        .await;
    let id = ExternalId {
        provider: "tmdb".into(),
        kind: ItemKind::Series,
        id: "42".into(),
    };
    let m = provider(&server).await.fetch(&id, &cs()).await.unwrap();
    assert_eq!(m.kind, ItemKind::Series);
    assert_eq!(m.runtime_minutes, Some(50));
    assert_eq!(m.seasons.len(), 2);
    let s1 = &m.seasons[1];
    assert_eq!((s1.season_number, s1.title.as_str()), (1, "Série 1"));
    assert_eq!(s1.episodes[0].title, "Mrtvej");
    assert_eq!(s1.episodes[1].title, "Episode 2");
    assert_eq!(s1.episodes[1].overview.as_deref(), Some("English overview"));
}

#[tokio::test]
async fn retries_on_rate_limit() {
    let server = MockServer::start().await;
    Mock::given(path("/3/search/tv"))
        .respond_with(ResponseTemplate::new(429).insert_header("retry-after", "0"))
        .up_to_n_times(2)
        .mount(&server)
        .await;
    Mock::given(path("/3/search/tv"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": 7, "name": "Most!", "first_air_date": "2019-01-07" }
        ] })),
        )
        .mount(&server)
        .await;
    let q = SearchQuery {
        query: "most".into(),
        kind: ItemKind::Series,
        year: None,
        lang: cs(),
    };
    let results = provider(&server).await.search(&q).await.unwrap();
    assert_eq!(results[0].external_id.kind, ItemKind::Series);
    assert_eq!(results[0].year, Some(2019));
}

#[tokio::test]
async fn invalid_token_and_missing_item() {
    let server = MockServer::start().await;
    Mock::given(path("/3/search/movie"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(path("/3/movie/999"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let tmdb = provider(&server).await;
    let q = SearchQuery {
        query: "x".into(),
        kind: ItemKind::Movie,
        year: None,
        lang: cs(),
    };
    assert!(matches!(
        tmdb.search(&q).await,
        Err(ExtError::Unauthorized(_))
    ));
    let id = ExternalId {
        provider: "tmdb".into(),
        kind: ItemKind::Movie,
        id: "999".into(),
    };
    assert!(matches!(
        tmdb.fetch(&id, &cs()).await,
        Err(ExtError::NotFound)
    ));
}

#[tokio::test]
async fn check_without_token_is_not_configured() {
    let empty = Arc::new(Settings(HashMap::new()));
    let tmdb = TmdbProvider::new(empty.clone(), "http://127.0.0.1:1");
    assert!(matches!(
        tmdb.check(empty.as_ref()).await,
        Err(ExtError::NotConfigured(_))
    ));
}

#[tokio::test]
async fn poster_only_in_original_language_is_used() {
    let server = MockServer::start().await;
    // the poster is not present in the server language, English or without a language
    Mock::given(path("/3/movie/7"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Hranice věrnosti", "original_title": "Hranice vernosti", "original_language": "sk",
            "release_date": "2026-01-01", "overview": "", "genres": [], "external_ids": {},
            "poster_path": "/main.jpg",
            "images": { "posters": [], "backdrops": [{ "file_path": "/b.jpg", "iso_639_1": null }], "logos": [] }
        })))
        .mount(&server)
        .await;
    // all title images: German and Slovak poster
    Mock::given(path("/3/movie/7/images"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "posters": [
                { "file_path": "/de.jpg", "iso_639_1": "de" },
                { "file_path": "/sk.jpg", "iso_639_1": "sk" }
            ],
            "backdrops": [], "logos": []
        })))
        .mount(&server)
        .await;
    let id = ExternalId {
        provider: "tmdb".into(),
        kind: ItemKind::Movie,
        id: "7".into(),
    };
    let refs = provider(&server).await.images(&id).await.unwrap();
    let posters: Vec<&str> = refs
        .iter()
        .filter(|r| r.kind == ImageKind::Poster)
        .map(|r| r.url.rsplit('/').next().unwrap())
        .collect();
    // original language first, the backdrop without a language stays from the first response
    assert_eq!(posters, ["sk.jpg", "de.jpg"]);
    assert_eq!(
        refs.iter()
            .filter(|r| r.kind == ImageKind::Backdrop)
            .count(),
        1
    );
}
