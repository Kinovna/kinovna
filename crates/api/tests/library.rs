//! S4 integration tests: TMDB search and item creation, adding sources from disk
//! and from an HTTP link, a whole season from a folder, an item without TMDB, rematch, edits, images.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{FileServer, TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// Small poster for the mock TMDB.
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
    get("/3/search/movie")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": 438631, "title": "Duna", "original_title": "Dune", "release_date": "2021-09-15", "poster_path": "/duna.jpg" }
        ] })))
        .mount(&server)
        .await;
    get("/3/movie/438631")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Duna", "original_title": "Dune", "release_date": "2021-09-15", "overview": "Paul Atreides…",
            "runtime": 155, "genres": [{ "name": "Sci-Fi" }], "external_ids": { "imdb_id": "tt1160419" },
            "images": { "posters": [{ "file_path": "/duna.jpg", "iso_639_1": "cs" }],
                        "backdrops": [{ "file_path": "/duna-bg.jpg", "iso_639_1": null }] }
        })))
        .mount(&server)
        .await;
    get("/3/movie/603")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "title": "Matrix", "original_title": "The Matrix", "release_date": "1999-03-31", "overview": "Neo…",
            "genres": [{ "name": "Akční" }]
        })))
        .mount(&server)
        .await;
    get("/3/tv/1399")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Most!", "first_air_date": "2019-01-07", "overview": "Seriál", "seasons": [{ "season_number": 1 }]
        })))
        .mount(&server)
        .await;
    get("/3/tv/1399/season/1")
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Série 1", "episodes": [
                { "episode_number": 1, "name": "Mrtvej", "overview": "První díl" },
                { "episode_number": 2, "name": "Klára", "overview": "Druhý díl" }
            ]
        })))
        .mount(&server)
        .await;
    for img in ["/img/duna.jpg", "/img/duna-bg.jpg"] {
        get(img)
            .respond_with(ResponseTemplate::new(200).set_body_bytes(jpeg()))
            .mount(&server)
            .await;
    }
    server
}

async fn admin(app: &TestApp) -> String {
    token(&app.setup_admin().await, "access_token")
}

async fn add_root(app: &TestApp, admin: &str) -> (String, PathBuf) {
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(&dir).unwrap();
    let res = app
        .post(
            "/api/v1/admin/roots",
            Some(admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    (res.body["id"].as_str().unwrap().to_owned(), dir)
}

async fn create(app: &TestApp, admin: &str, body: Value) -> Value {
    let res = app.post("/api/v1/admin/items", Some(admin), body).await;
    assert!(
        res.status == StatusCode::CREATED || res.status == StatusCode::OK,
        "{}",
        res.raw
    );
    res.body
}

async fn analyze(app: &TestApp, admin: &str, item: &str, sources: Value) -> Value {
    let res = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(admin),
            json!({ "sources": sources }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body
}

async fn commit(app: &TestApp, admin: &str, item: &str, sources: Value) -> common::Response {
    app.post(
        &format!("/api/v1/admin/items/{item}/sources/commit"),
        Some(admin),
        json!({ "sources": sources }),
    )
    .await
}

async fn detail(app: &TestApp, token: &str, item: &str) -> Value {
    let res = app.get(&format!("/api/v1/items/{item}"), Some(token)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn tmdb_movie_with_local_source(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    std::fs::create_dir_all(dir.join("Duna (2021)")).unwrap();
    generate_mkv(&dir.join("Duna (2021)/Duna.2021.mkv"));
    std::fs::write(
        dir.join("Duna (2021)/Duna.2021.cs.forced.srt"),
        "1\n00:00:00,100 --> 00:00:00,500\nX\n",
    )
    .unwrap();

    let search = app
        .get(
            "/api/v1/admin/tmdb/search?q=duna&kind=movie&year=2021",
            Some(&admin),
        )
        .await;
    assert_eq!(search.status, StatusCode::OK, "{}", search.raw);
    assert_eq!(search.body[0]["tmdb_id"], 438631);
    assert_eq!(search.body[0]["existing_item_id"], Value::Null);

    let movie = create(&app, &admin, json!({ "kind": "movie", "tmdb_id": 438631 })).await;
    let id = movie["id"].as_str().unwrap().to_owned();
    assert_eq!(movie["title"], "Duna");
    assert_eq!(movie["genres"], json!(["Sci-Fi"]));
    assert_eq!(movie["imdb_id"], "tt1160419");
    // the same title again → the existing item
    let again = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "tmdb_id": 438631 }),
        )
        .await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.body["id"], movie["id"]);
    let search = app
        .get("/api/v1/admin/tmdb/search?q=duna&kind=movie", Some(&admin))
        .await;
    assert_eq!(search.body[0]["existing_item_id"], movie["id"]);

    // source from disk
    let previews = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Duna (2021)/Duna.2021.mkv" }]),
    )
    .await;
    let p = &previews[0];
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["suggested_target"]["item_id"], movie["id"]);
    assert_eq!(p["parsed"]["title"], "Duna");
    assert_eq!(p["parsed"]["year"], 2021);
    assert_eq!(p["suggested_label"], "SD");
    assert_eq!(p["external_tracks"][0]["language"], "cze");
    assert_eq!(p["external_tracks"][0]["is_forced"], true);
    let external = p["external_tracks"][0].clone();
    let res = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": p["preview_id"], "label": "Testovací verze",
                 "external_tracks": [{ "type": "local", "root_id": root_id, "rel_path": external["rel_path"],
                                       "language": "cze", "forced": true }] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);

    let d = detail(&app, &admin, &id).await;
    let v = &d["versions"][0];
    assert_eq!(v["label"], "Testovací verze");
    assert_eq!(
        v["badges"],
        json!(["SD", "EAC3 5.1", "CZ · EN audio", "CZ subtitles"])
    );
    assert_eq!(v["streams"].as_array().unwrap().len(), 4);
    assert_eq!(v["external_tracks"][0]["is_forced"], true);
    assert_eq!(v["source"]["rel_path"], "Duna (2021)/Duna.2021.mkv");

    // the same file a second time: a warning and 409
    let dup = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Duna (2021)/Duna.2021.mkv" }]),
    )
    .await;
    assert!(
        dup[0]["warnings"]
            .as_array()
            .unwrap()
            .contains(&json!("already_in_library"))
    );
    let conflict = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": dup[0]["preview_id"] }]),
    )
    .await;
    assert_eq!(conflict.status, StatusCode::CONFLICT);
    // the preview is no longer valid after commit
    let used = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": p["preview_id"] }]),
    )
    .await;
    assert_eq!(used.status, StatusCode::UNPROCESSABLE_ENTITY);

    // a manual track edit survives re-analysis
    let audio = v["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["codec"] == "aac")
        .unwrap();
    let patched = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/streams/{}", audio["id"].as_str().unwrap()),
            Some(&admin),
            Some(json!({ "language": "sk" })),
        )
        .await;
    assert_eq!(patched.status, StatusCode::OK, "{}", patched.raw);
    assert_eq!(patched.body["audio_languages"], json!(["cze", "slo"]));
    let file_id = v["id"].as_str().unwrap();
    let re = app
        .post(
            &format!("/api/v1/admin/files/{file_id}/reanalyze"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(re.status, StatusCode::OK, "{}", re.raw);
    let aac = re.body["streams"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["codec"] == "aac")
        .unwrap();
    assert_eq!(aac["language"], "slo");
    assert_eq!(aac["overridden"], json!(["language"]));

    // images are downloaded in the background
    let mut poster = Value::Null;
    for _ in 0..50 {
        poster = detail(&app, &admin, &id).await["images"]["poster"].clone();
        if !poster.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let poster = poster.as_str().expect("poster was downloaded").to_owned();
    let original = app.get(&poster, None).await;
    assert_eq!(original.status, StatusCode::OK);
    let thumb = app
        .call(Method::GET, &format!("{poster}&w=200"), None, None)
        .await;
    assert_eq!(thumb.status, StatusCode::OK);
    let unsigned = app.get(poster.split('?').next().unwrap(), None).await;
    assert_eq!(unsigned.status, StatusCode::FORBIDDEN);

    // list filters
    let list = app.get("/api/v1/items?audio_lang=cs", Some(&admin)).await;
    assert_eq!(list.body["items"][0]["id"], movie["id"]);
    assert_eq!(list.body["items"][0]["badges"][0], "SD");
    let none = app
        .get("/api/v1/items?resolution=2160p", Some(&admin))
        .await;
    assert_eq!(none.body["items"], json!([]));

    // rematch and lock
    let lock = app
        .post(
            &format!("/api/v1/admin/items/{id}/lock"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(lock.body["metadata_locked"], true);
    let rematch = app
        .put(
            &format!("/api/v1/admin/items/{id}/match"),
            Some(&admin),
            json!({ "tmdb_id": 603 }),
        )
        .await;
    assert_eq!(rematch.status, StatusCode::OK, "{}", rematch.raw);
    assert_eq!(rematch.body["title"], "Matrix");
    assert_eq!(rematch.body["metadata_locked"], true);
    assert_eq!(
        rematch.body["versions"].as_array().unwrap().len(),
        1,
        "files stay"
    );
    let edited = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{id}"),
            Some(&admin),
            Some(json!({ "title": "Matrix (CZ)" })),
        )
        .await;
    assert_eq!(edited.body["title"], "Matrix (CZ)");

    // a regular user does not see the origin of files
    let user = app.create_user(&admin, "petra").await;
    let as_user = detail(&app, &token(&user, "access_token"), &id).await;
    assert!(as_user["versions"][0].get("source").is_none());

    // removing a source does not delete the file on disk
    let del = app
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/files/{file_id}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    assert!(dir.join("Duna (2021)/Duna.2021.mkv").exists());

    // deleting from disk too (only from a writable root): add the version again together with subtitles next to the video
    let res = app
        .put(
            &format!("/api/v1/admin/roots/{root_id}"),
            Some(&admin),
            json!({ "name": "Knihovna", "writable": true }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let previews = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Duna (2021)/Duna.2021.mkv" }]),
    )
    .await;
    let p = &previews[0];
    let res = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": p["preview_id"],
                 "external_tracks": [{ "type": "local", "root_id": root_id, "rel_path": external["rel_path"],
                                       "language": "cze", "forced": true }] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let file_id = detail(&app, &admin, &id).await["versions"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let url = format!("/api/v1/admin/files/{file_id}?delete_from_disk=true");

    // `library.delete` alone is not enough: 403 and nothing is deleted
    let res = app
        .post(
            "/api/v1/admin/roles",
            Some(&admin),
            json!({ "name": "Mazač", "permissions": ["library.delete"] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let role = res.body["key"].as_str().unwrap().to_owned();
    let editor = app.create_user(&admin, "mazac").await;
    let editor_id = editor["user"]["id"].as_str().unwrap().to_owned();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{editor_id}"),
            Some(&admin),
            Some(json!({ "role": role })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let editor = token(&editor, "access_token");
    let denied = app.call(Method::DELETE, &url, Some(&editor), None).await;
    assert_eq!(denied.status, StatusCode::FORBIDDEN, "{}", denied.raw);
    assert!(dir.join("Duna (2021)/Duna.2021.mkv").exists());
    assert_eq!(
        detail(&app, &admin, &id).await["versions"][0]["id"],
        file_id
    );

    // with `library.delete_files` (an administrator has everything) the video, subtitles next to it and the version disappear
    // images and NFO named after the video go too, those of another video and the folder's poster stay
    for name in [
        "Duna.2021-thumb.jpg",
        "Duna.2021.nfo",
        "Duna.2021.2160p-thumb.jpg",
        "poster.jpg",
    ] {
        std::fs::write(dir.join("Duna (2021)").join(name), b"x").unwrap();
    }
    std::fs::write(dir.join("Duna (2021)/Duna.2021.2160p.mkv"), b"x").unwrap();
    let del = app.call(Method::DELETE, &url, Some(&admin), None).await;
    assert_eq!(del.status, StatusCode::NO_CONTENT, "{}", del.raw);
    assert!(!dir.join("Duna (2021)/Duna.2021.mkv").exists());
    assert!(!dir.join("Duna (2021)/Duna.2021.cs.forced.srt").exists());
    assert!(!dir.join("Duna (2021)/Duna.2021-thumb.jpg").exists());
    assert!(!dir.join("Duna (2021)/Duna.2021.nfo").exists());
    assert!(dir.join("Duna (2021)/Duna.2021.2160p-thumb.jpg").exists());
    assert!(dir.join("Duna (2021)/poster.jpg").exists());
    assert_eq!(detail(&app, &admin, &id).await["versions"], json!([]));
}

/// File server with Range and a required Authorization header.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn manual_item_with_http_source(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let tmp = app.dir.path().join("gen.mkv");
    generate_mkv(&tmp);
    let files = MockServer::start().await;
    Mock::given(path("/video/Domaci.Video.2020.mkv"))
        .and(header("authorization", "Bearer tajny-token-123"))
        .respond_with(FileServer(std::fs::read(&tmp).unwrap()))
        .mount(&files)
        .await;
    Mock::given(path("/video/Domaci.Video.2020.mkv"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&files)
        .await;
    Mock::given(path("/subs/domaci.cs.srt"))
        .respond_with(
            ResponseTemplate::new(200).set_body_string("1\n00:00:00,100 --> 00:00:00,500\nAhoj\n"),
        )
        .mount(&files)
        .await;

    // an item without TMDB
    let item = create(
        &app,
        &admin,
        json!({ "kind": "movie", "title": "Domácí video", "year": 2020 }),
    )
    .await;
    let id = item["id"].as_str().unwrap().to_owned();
    assert_eq!(item["tmdb_id"], Value::Null);

    let url = format!("{}/video/Domaci.Video.2020.mkv", files.uri());
    let no_auth = analyze(&app, &admin, &id, json!([{ "type": "http", "url": url }])).await;
    assert_eq!(no_auth[0]["ok"], false);

    let previews = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "http", "url": url, "headers": { "Authorization": "Bearer tajny-token-123" } }]),
    )
    .await;
    let p = &previews[0];
    assert_eq!(p["ok"], true, "{p}");
    assert_eq!(p["source"]["has_headers"], true);
    assert!(!previews.to_string().contains("tajny-token-123"));
    assert_eq!(p["parsed"]["title"], "Domaci Video");

    // a redirect on a source with headers is not allowed
    let redirect = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "http", "url": url, "headers": { "Authorization": "Bearer tajny-token-123" }, "delivery_mode": "redirect" }]),
    )
    .await;
    assert_eq!(redirect[0]["ok"], false);

    let res = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": p["preview_id"], "generate_compat_audio": true,
                 "external_tracks": [{ "type": "http", "url": format!("{}/subs/domaci.cs.srt", files.uri()), "language": "cs" }] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    // EAC3 is compatible, gen_audio is not enqueued
    assert_eq!(res.body[0]["gen_audio_job"], Value::Null);

    let d = app.get(&format!("/api/v1/items/{id}"), Some(&admin)).await;
    assert!(
        !d.raw.contains("tajny-token-123"),
        "headers are never returned"
    );
    let v = &d.body["versions"][0];
    assert_eq!(v["source"]["kind"], "http");
    assert_eq!(v["source"]["has_headers"], true);
    assert_eq!(v["external_tracks"][0]["source"], "http");
    assert_eq!(v["external_tracks"][0]["language"], "cze");

    let stored: Vec<u8> = sqlx::query_scalar("SELECT http_headers FROM media_files")
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("tajny-token-123"));

    // re-analysis of an HTTP source with stored (encrypted) headers
    let file_id = v["id"].as_str().unwrap();
    let re = app
        .post(
            &format!("/api/v1/admin/files/{file_id}/reanalyze"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(re.status, StatusCode::OK, "{}", re.raw);

    // replacing the headers with bad ones → re-analysis fails
    let bad = app
        .put(
            &format!("/api/v1/admin/files/{file_id}"),
            Some(&admin),
            json!({ "headers": { "Authorization": "Bearer spatny" } }),
        )
        .await;
    assert_eq!(bad.status, StatusCode::OK);
    let re = app
        .post(
            &format!("/api/v1/admin/files/{file_id}/reanalyze"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_ne!(re.status, StatusCode::OK);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn series_season_from_folder(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let season_dir = dir.join("Most!/Série 1");
    std::fs::create_dir_all(&season_dir).unwrap();
    generate_mkv(&season_dir.join("Most!.S01E01.mkv"));
    std::fs::copy(
        season_dir.join("Most!.S01E01.mkv"),
        season_dir.join("Most!.S01E02.mkv"),
    )
    .unwrap();
    std::fs::copy(
        season_dir.join("Most!.S01E01.mkv"),
        season_dir.join("Most!.S01E03.mkv"),
    )
    .unwrap();

    let series = create(&app, &admin, json!({ "kind": "series", "tmdb_id": 1399 })).await;
    let id = series["id"].as_str().unwrap().to_owned();
    let seasons = app
        .get(&format!("/api/v1/items/{id}/children"), Some(&admin))
        .await
        .body;
    assert_eq!(seasons[0]["title"], "Série 1");
    let season_id = seasons[0]["id"].as_str().unwrap().to_owned();
    let episodes = app
        .get(&format!("/api/v1/items/{season_id}/children"), Some(&admin))
        .await
        .body;
    assert_eq!(episodes.as_array().unwrap().len(), 2);
    assert_eq!(
        episodes[0]["available"], false,
        "an episode without a file is shown as missing"
    );

    let previews = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Most!" }]),
    )
    .await;
    assert_eq!(
        previews.as_array().unwrap().len(),
        3,
        "the whole folder recursively"
    );
    assert_eq!(previews[0]["suggested_target"]["episode_number"], 1);
    assert_eq!(previews[1]["suggested_target"]["episode_number"], 2);
    // E03 is not in TMDB → no suggestion, commit without a target fails
    assert_eq!(previews[2]["suggested_target"], Value::Null);
    let no_target = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": previews[2]["preview_id"] }]),
    )
    .await;
    assert_eq!(no_target.status, StatusCode::UNPROCESSABLE_ENTITY);

    // confirmed mapping (E02 manually redirected to E02, a movie rejected as a target)
    let wrong = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": previews[0]["preview_id"], "target_item_id": season_id }]),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNPROCESSABLE_ENTITY);
    let res = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": previews[0]["preview_id"] },
               { "preview_id": previews[1]["preview_id"], "target_item_id": previews[1]["suggested_target"]["item_id"] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);

    let episodes = app
        .get(&format!("/api/v1/items/{season_id}/children"), Some(&admin))
        .await
        .body;
    for e in episodes.as_array().unwrap() {
        assert_eq!(e["available"], true, "{e}");
        assert_eq!(e["versions"], 1);
    }
    // manual episode 3 and assigning the remaining file
    let e3 = create(
        &app,
        &admin,
        json!({ "kind": "episode", "title": "Bonus", "parent_id": season_id, "episode_number": 3 }),
    )
    .await;
    let res = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": previews[2]["preview_id"], "target_item_id": e3["id"] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let dup = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "episode", "title": "X", "parent_id": season_id, "episode_number": 3 }),
        )
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn file_transform_change_is_verified(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let plain_path = dir.join("plain.mkv");
    generate_mkv(&plain_path);
    let plain = std::fs::read(&plain_path).unwrap();
    let key = [0xa1u8, 0xb2, 0xc3, 0xd4];
    let mut encrypted: Vec<u8> = plain[..1024]
        .iter()
        .zip(key.iter().cycle())
        .map(|(b, k)| b ^ k)
        .collect();
    encrypted.extend_from_slice(&plain[1024..]);
    std::fs::write(dir.join("Sifrovany.2020.mkv"), &encrypted).unwrap();

    let item = create(
        &app,
        &admin,
        json!({ "kind": "movie", "title": "Šifrovaný" }),
    )
    .await;
    let id = item["id"].as_str().unwrap().to_owned();
    let previews = analyze(
        &app,
        &admin,
        &id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Sifrovany.2020.mkv",
                 "transform": { "transform_id": "xor-header", "config": { "key": "a1b2c3d4", "length": 1024 } } }]),
    )
    .await;
    assert_eq!(previews[0]["ok"], true, "{}", previews[0]);
    assert_eq!(previews[0]["transform_id"], "xor-header");
    let res = commit(
        &app,
        &admin,
        &id,
        json!([{ "preview_id": previews[0]["preview_id"] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let file_id = res.body[0]["file_id"].as_str().unwrap().to_owned();

    let stored: Vec<u8> = sqlx::query_scalar("SELECT transform_config FROM media_files")
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("a1b2c3d4"));
    let d = detail(&app, &admin, &id).await;
    assert_eq!(d["versions"][0]["source"]["transform_id"], "xor-header");
    assert!(!d.to_string().contains("a1b2c3d4"));

    // removing the transformation: the file cannot be read without it → the change is not saved
    let removed = app
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/files/{file_id}/transform"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(removed.status, StatusCode::BAD_REQUEST, "{}", removed.raw);
    assert_eq!(
        detail(&app, &admin, &id).await["versions"][0]["source"]["transform_id"],
        "xor-header"
    );

    // re-analysis with a stored transformation works
    let re = app
        .post(
            &format!("/api/v1/admin/files/{file_id}/reanalyze"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(re.status, StatusCode::OK, "{}", re.raw);
    // a redirect on a source with a transformation is not allowed
    let redirect = app
        .put(
            &format!("/api/v1/admin/files/{file_id}"),
            Some(&admin),
            json!({ "delivery_mode": "redirect" }),
        )
        .await;
    assert_eq!(redirect.status, StatusCode::UNPROCESSABLE_ENTITY);
}

/// Scan: clear findings (the next episode of a series and a movie version from the library in the same folder)
/// are added straight to the library, unclear ones stay in the approval queue.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn scan_adds_clear_files_of_known_titles(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let show = dir.join("Shows/Most! (2019)/Season 01");
    let movie = dir.join("Movies/Duna (2021)");
    std::fs::create_dir_all(&show).unwrap();
    std::fs::create_dir_all(&movie).unwrap();
    generate_mkv(&show.join("Most! S01E01.mkv"));
    generate_mkv(&movie.join("Duna (2021).mkv"));

    // in the library: a series with a first episode and a movie with one version
    let series = create(&app, &admin, json!({ "kind": "series", "tmdb_id": 1399 })).await;
    let series_id = series["id"].as_str().unwrap().to_owned();
    let previews = analyze(
        &app,
        &admin,
        &series_id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Shows/Most! (2019)/Season 01/Most! S01E01.mkv" }]),
    )
    .await;
    let res = commit(
        &app,
        &admin,
        &series_id,
        json!([{ "preview_id": previews[0]["preview_id"], "target_item_id": previews[0]["suggested_target"]["id"] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let duna = create(&app, &admin, json!({ "kind": "movie", "tmdb_id": 438631 })).await;
    let duna_id = duna["id"].as_str().unwrap().to_owned();
    let previews = analyze(
        &app,
        &admin,
        &duna_id,
        json!([{ "type": "local", "root_id": root_id, "rel_path": "Movies/Duna (2021)/Duna (2021).mkv" }]),
    )
    .await;
    let res = commit(
        &app,
        &admin,
        &duna_id,
        json!([{ "preview_id": previews[0]["preview_id"] }]),
    )
    .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);

    // new files on disk
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        std::fs::copy(from, to).unwrap();
    };
    copy(
        &show.join("Most! S01E01.mkv"),
        &show.join("Most! S01E02.mkv"),
    ); // clear
    copy(
        &show.join("Most! S01E01.mkv"),
        &show.join("Most! S01E03.mkv"),
    ); // TMDB does not know it: the series and number are clear, the episode is created
    copy(
        &movie.join("Duna (2021).mkv"),
        &movie.join("Duna (2021) - 4K.mkv"),
    ); // clear
    copy(
        &movie.join("Duna (2021).mkv"),
        &movie.join("Jiny film (1999).mkv"),
    ); // a different year
    copy(
        &movie.join("Duna (2021).mkv"),
        &movie.join("Duna (2021)-sample.mkv"),
    ); // a sample

    let uri = format!("/api/v1/admin/roots/{root_id}/scan");
    let res = app.post(&uri, Some(&admin), json!({})).await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    let mut status = Value::Null;
    for _ in 0..300 {
        status = app.get(&uri, Some(&admin)).await.body;
        if status["running"] == false {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(status["error"], Value::Null, "{status}");
    assert_eq!(status["imported"], 3, "{status}");
    assert_eq!(status["added"], 2, "{status}");

    let queue = app.get("/api/v1/admin/pending", Some(&admin)).await.body;
    let mut queued: Vec<&str> = queue
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["rel_path"].as_str().unwrap())
        .collect();
    queued.sort_unstable();
    assert_eq!(
        queued,
        [
            "Movies/Duna (2021)/Duna (2021)-sample.mkv",
            "Movies/Duna (2021)/Jiny film (1999).mkv",
        ]
    );
    // an episode that TMDB does not know was created with a number and a file
    let episodes: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT e.episode_number, (SELECT COUNT(*) FROM media_files f WHERE f.media_item_id = e.id)
         FROM media_items e JOIN media_items s ON s.id = e.parent_id
         WHERE s.parent_id = UNHEX(REPLACE(?, '-', '')) AND s.season_number = 1 ORDER BY e.episode_number",
    )
    .bind(&series_id)
    .fetch_all(app.state.db())
    .await
    .unwrap();
    assert!(episodes.contains(&(3, 1)), "{episodes:?}");
    // the second movie version and episode E02 are in the library
    assert_eq!(
        detail(&app, &admin, &duna_id).await["versions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

/// Scan: a new title that can be recognized unambiguously on TMDB (name and year) is created
/// and the file is added automatically; without a year or with the setting off it goes to the queue.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn scan_identifies_new_titles_by_name_and_year(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = tmdb().await;
    Mock::given(method("GET"))
        .and(path("/3/search/tv"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "results": [
            { "id": 1399, "name": "Most!", "first_air_date": "2019-01-07" }
        ] })),
        )
        .mount(&server)
        .await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let movie = dir.join("Movies/Dune (2021)");
    let show = dir.join("Shows/Most! (2019)/Season 01");
    std::fs::create_dir_all(&movie).unwrap();
    std::fs::create_dir_all(&show).unwrap();
    generate_mkv(&movie.join("Dune.2021.1080p.mkv")); // original title and year match
    std::fs::copy(
        movie.join("Dune.2021.1080p.mkv"),
        show.join("Most! S01E02.mkv"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("Movies/Bez roku")).unwrap();
    std::fs::copy(
        movie.join("Dune.2021.1080p.mkv"),
        dir.join("Movies/Bez roku/Dune.mkv"),
    )
    .unwrap();

    let uri = format!("/api/v1/admin/roots/{root_id}/scan");
    let res = app.post(&uri, Some(&admin), json!({})).await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    let mut status = Value::Null;
    for _ in 0..300 {
        status = app.get(&uri, Some(&admin)).await.body;
        if status["running"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status["error"], Value::Null, "{status}");
    assert_eq!(status["imported"], 2, "{status}");
    assert_eq!(status["added"], 1, "{status}");

    let movies = app.get("/api/v1/items?kind=movie", Some(&admin)).await.body;
    assert_eq!(movies["items"][0]["title"], "Duna", "{movies}");
    let queue = app.get("/api/v1/admin/pending", Some(&admin)).await.body;
    assert_eq!(queue[0]["rel_path"], "Movies/Bez roku/Dune.mkv", "{queue}");
}

/// Import from a source with different numbering (Jellyfin by TVDB): the episode is found by air
/// date, an ambiguous date does not decide.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn import_finds_episodes_by_air_date(pool: MySqlPool) {
    use kinovna_api::services::library_import::HostImport;
    use kinovna_extensions::import::{ImportRequest, LibraryImport};
    use kinovna_extensions::types::ItemKind;

    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/3/tv/2001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Specialisté", "first_air_date": "2017-02-01", "seasons": [{ "season_number": 1 }]
        })))
        .mount(&server)
        .await;
    // TMDB: a single season, Jellyfin has the second episode as S02E01
    Mock::given(method("GET"))
        .and(path("/3/tv/2001/season/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Série 1", "episodes": [
                { "episode_number": 1, "name": "Jedna", "air_date": "2017-02-01" },
                { "episode_number": 2, "name": "Dva", "air_date": "2018-09-05" },
                { "episode_number": 3, "name": "Tři", "air_date": "2018-09-12" },
                { "episode_number": 4, "name": "Čtyři", "air_date": "2018-09-12" }
            ]
        })))
        .mount(&server)
        .await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let season = dir.join("Specialisté (2017)/Season 02");
    std::fs::create_dir_all(&season).unwrap();
    generate_mkv(&season.join("S02E01.mkv"));
    for name in ["S02E02.mkv", "S02E03.mkv"] {
        std::fs::copy(season.join("S02E01.mkv"), season.join(name)).unwrap();
    }
    let import = HostImport(app.state.clone());
    let request = |file: &str, episode: u16, aired: &str| ImportRequest {
        kind: ItemKind::Series,
        tmdb_id: 2001,
        season: Some(2),
        episode: Some(episode),
        root_id: root_id.parse().unwrap(),
        rel_path: format!("Specialisté (2017)/Season 02/{file}"),
        label: None,
        provider: None,
        external_id: None,
        air_date: Some(aired.into()),
    };

    // S02E01 per Jellyfin = TMDB S01E02 (same date, also with a time as from Jellyfin)
    let outcome = import
        .import(
            "jellyfin",
            request("S02E01.mkv", 1, "2018-09-05T00:00:00.0000000Z"),
        )
        .await
        .unwrap();
    let episode = detail(&app, &admin, &outcome.item_id.to_string()).await;
    assert_eq!(
        (
            episode["season_number"].as_i64(),
            episode["episode_number"].as_i64()
        ),
        (Some(1), Some(2)),
        "{episode}"
    );
    // a date shifted by a day (premiere elsewhere) is found too
    let outcome = import
        .import("jellyfin", request("S02E02.mkv", 2, "2018-09-04"))
        .await
        .unwrap();
    let episode = detail(&app, &admin, &outcome.item_id.to_string()).await;
    assert_eq!(episode["episode_number"].as_i64(), Some(2), "{episode}");
    // two episodes on the same day: does not decide, S02E03 is not in TMDB → error
    let err = import
        .import("jellyfin", request("S02E03.mkv", 3, "2018-09-12"))
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("is not in the TMDB metadata"),
        "{err}"
    );
}

/// 1:1 copy from Jellyfin: a title from TMDB is taken over with the Jellyfin structure (seasons, numbers,
/// names), a file without analysis with tracks from the source, leftovers of the TMDB structure are cleaned up
/// and a TMDB refresh does not change the taken-over title.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn mirror_takes_the_structure_from_the_source(pool: MySqlPool) {
    use kinovna_api::services::library_import::HostImport;
    use kinovna_extensions::mirror::{
        LibraryMirror, MirrorEpisode, MirrorFile, MirrorMeta, MirrorRequest, MirrorSeason,
        MirrorStatus, MirrorStream, MirrorTitle,
    };
    use kinovna_extensions::types::ItemKind;

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/3/tv/2001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Specialisté (TMDB)", "first_air_date": "2017-02-01", "seasons": [{ "season_number": 1 }]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/3/tv/2001/season/1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "name": "Série 1", "episodes": [
                { "episode_number": 1, "name": "TMDB 1" }, { "episode_number": 2, "name": "TMDB 2" },
                { "episode_number": 3, "name": "TMDB 3" }
            ]
        })))
        .mount(&server)
        .await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let season = dir.join("Specialisté (2017)/Season 02");
    std::fs::create_dir_all(&season).unwrap();
    // the files are not video: nothing is analyzed, tracks come from the source
    for name in ["S02E01.mkv", "S02E02.mkv"] {
        std::fs::write(season.join(name), b"not a video").unwrap();
    }
    std::fs::write(
        season.join("S02E01.cs.srt"),
        "1\n00:00:01,000 --> 00:00:02,000\nAhoj\n",
    )
    .unwrap();
    let series = create(&app, &admin, json!({ "kind": "series", "tmdb_id": 2001 })).await;
    let series_id = series["id"].as_str().unwrap().to_owned();

    let mirror = HostImport(app.state.clone());
    let request = |file: &str, episode: u16, name: &str| MirrorRequest {
        title: MirrorTitle {
            kind: ItemKind::Series,
            meta: MirrorMeta {
                source_id: "jf-series".into(),
                title: "Specialisté".into(),
                year: Some(2017),
                overview: Some("Z Jellyfinu".into()),
                ..MirrorMeta::default()
            },
            external_ids: [
                ("tmdb".to_owned(), "2001".to_owned()),
                ("tvdb".to_owned(), "331".to_owned()),
            ]
            .into_iter()
            .collect(),
        },
        season: Some(MirrorSeason {
            number: 2,
            meta: MirrorMeta {
                source_id: "jf-season-2".into(),
                title: "Série 2".into(),
                ..MirrorMeta::default()
            },
        }),
        episode: Some(MirrorEpisode {
            number: episode,
            number_end: None,
            meta: MirrorMeta {
                source_id: format!("jf-ep-{episode}"),
                title: name.into(),
                air_date: Some("2018-09-05".into()),
                ..MirrorMeta::default()
            },
        }),
        file: MirrorFile {
            added_at: None,
            root_id: root_id.parse().unwrap(),
            rel_path: format!("Specialisté (2017)/Season 02/{file}"),
            size: Some(11),
            container: Some("mkv".into()),
            duration_ms: Some(3_000_000),
            bitrate: None,
            chapters: 0,
            streams: vec![
                MirrorStream {
                    index: 0,
                    kind: "video".into(),
                    codec: "h264".into(),
                    level: Some("41".into()),
                    width: Some(1920),
                    height: Some(1080),
                    ..MirrorStream::default()
                },
                MirrorStream {
                    index: 1,
                    kind: "audio".into(),
                    codec: "eac3".into(),
                    language: Some("cze".into()),
                    channels: Some(6),
                    spatial: Some("atmos".into()),
                    ..MirrorStream::default()
                },
            ],
        },
    };

    let first = mirror
        .mirror("jellyfin", request("S02E01.mkv", 1, "Vražda"))
        .await
        .unwrap();
    assert_eq!(first.status, MirrorStatus::Added);
    assert_eq!(
        first.title_id.to_string(),
        series_id,
        "the existing title from TMDB was taken over"
    );
    let second = mirror
        .mirror("jellyfin", request("S02E02.mkv", 2, "Únos"))
        .await
        .unwrap();
    // the same file again: only an update (no structure change)
    let again = mirror
        .mirror("jellyfin", request("S02E02.mkv", 2, "Únos (opraveno)"))
        .await
        .unwrap();
    assert_eq!(again.status, MirrorStatus::Updated);
    assert_eq!(again.item_id, second.item_id);

    // TMDB season 1 without files is gone, only the Jellyfin structure remains
    let removed = mirror
        .finish_title("jellyfin", first.title_id)
        .await
        .unwrap();
    assert_eq!(removed, 4, "3 episodes and a season from TMDB");
    let detail_series = detail(&app, &admin, &series_id).await;
    assert_eq!(detail_series["title"], "Specialisté");
    let seasons = app
        .get(&format!("/api/v1/items/{series_id}/children"), Some(&admin))
        .await
        .body;
    assert_eq!(seasons.as_array().unwrap().len(), 1, "{seasons}");
    assert_eq!(seasons[0]["title"], "Série 2");
    let season_id = seasons[0]["id"].as_str().unwrap();
    let episodes = app
        .get(&format!("/api/v1/items/{season_id}/children"), Some(&admin))
        .await
        .body;
    let names: Vec<&str> = episodes
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["title"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Vražda", "Únos (opraveno)"]);

    // file: tracks from the source, subtitles next to the video
    let episode = detail(&app, &admin, &first.item_id.to_string()).await;
    let version = &episode["versions"][0];
    assert_eq!(version["streams"][0]["codec"], "h264", "{version}");
    assert_eq!(version["resolution_class"], "1080p", "{version}");
    assert_eq!(version["best_audio"], "EAC3 Atmos 5.1", "{version}");
    assert_eq!(version["audio_languages"], json!(["cze"]), "{version}");
    assert_eq!(
        version["external_tracks"][0]["language"], "cze",
        "{version}"
    );

    // a TMDB refresh does not change the taken-over title
    kinovna_api::services::library::refresh(&app.state, first.title_id)
        .await
        .unwrap();
    assert_eq!(
        detail(&app, &admin, &series_id).await["title"],
        "Specialisté"
    );
    let seasons = app
        .get(&format!("/api/v1/items/{series_id}/children"), Some(&admin))
        .await
        .body;
    assert_eq!(seasons.as_array().unwrap().len(), 1);
}

/// Copy from Jellyfin: what Jellyfin did not recognize (without a TMDB/IMDb/TVDB ID) is not created as a bare
/// title — a file in a library movie's folder is added as another version, otherwise it waits
/// in Found files; a bare title from an earlier copy is deleted.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn unidentified_source_items_follow_scan_rules(pool: MySqlPool) {
    use kinovna_api::services::library_import::HostImport;
    use kinovna_extensions::mirror::{
        LibraryMirror, MirrorFile, MirrorMeta, MirrorRequest, MirrorTitle,
    };
    use kinovna_extensions::types::ItemKind;

    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let duna = dir.join("Movies/Duna (2021)");
    let other = dir.join("Movies/Neznamy (1999)");
    std::fs::create_dir_all(&duna).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    generate_mkv(&duna.join("Duna (2021).mkv"));
    std::fs::copy(
        duna.join("Duna (2021).mkv"),
        duna.join("Duna (2021) UHDR sk cz.mkv"),
    )
    .unwrap();
    std::fs::copy(
        duna.join("Duna (2021).mkv"),
        other.join("Neznamy (1999).mkv"),
    )
    .unwrap();

    let mirror = HostImport(app.state.clone());
    let root: uuid::Uuid = root_id.parse().unwrap();
    let request = |source: &str, title: &str, rel: &str, ids: &[(&str, &str)]| MirrorRequest {
        title: MirrorTitle {
            kind: ItemKind::Movie,
            meta: MirrorMeta {
                source_id: source.into(),
                title: title.into(),
                year: Some(2021),
                ..MirrorMeta::default()
            },
            external_ids: ids
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        },
        season: None,
        episode: None,
        file: MirrorFile {
            added_at: None,
            root_id: root,
            rel_path: rel.into(),
            size: Some(10),
            container: Some("mkv".into()),
            duration_ms: None,
            bitrate: None,
            chapters: 0,
            streams: Vec::new(),
        },
    };
    // a recognized movie from Jellyfin
    let known = mirror
        .mirror(
            "jellyfin",
            request(
                "jf-duna",
                "Duna",
                "Movies/Duna (2021)/Duna (2021).mkv",
                &[("tmdb", "438631")],
            ),
        )
        .await
        .unwrap();
    // an earlier copy created a bare title with only a TVDB ID (without TMDB and IMDb)
    let bare = mirror
        .mirror(
            "jellyfin",
            request(
                "jf-bare",
                "Duna (2021) UHDR",
                "Movies/Duna (2021)/Duna (2021) UHDR sk cz.mkv",
                &[("tvdb", "1")],
            ),
        )
        .await
        .unwrap();
    assert_ne!(bare.item_id, known.item_id);

    // now Jellyfin did not recognize that file: the bare title is gone, the file as the second version of Dune
    let version = mirror
        .mirror(
            "jellyfin",
            request(
                "jf-bare",
                "Duna (2021) UHDR",
                "Movies/Duna (2021)/Duna (2021) UHDR sk cz.mkv",
                &[],
            ),
        )
        .await
        .unwrap();
    assert_eq!(version.item_id, known.item_id);
    let res = app
        .get(&format!("/api/v1/items/{}", bare.item_id), Some(&admin))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert_eq!(
        detail(&app, &admin, &known.item_id.to_string()).await["versions"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // unrecognized and unclear: no title, waits in Found files
    let err = mirror
        .mirror(
            "jellyfin",
            request(
                "jf-x",
                "Neznamy (1999)",
                "Movies/Neznamy (1999)/Neznamy (1999).mkv",
                &[],
            ),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("Found files"), "{err}");
    let queue = app.get("/api/v1/admin/pending", Some(&admin)).await.body;
    assert_eq!(
        queue[0]["rel_path"], "Movies/Neznamy (1999)/Neznamy (1999).mkv",
        "{queue}"
    );
}

/// Metadata source from a plugin (IMDb): search, a title only from IMDb (TMDB does not know it), refresh from it
/// and a fallback behind TMDB in automatic recognition in a scan.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn titles_from_another_metadata_source(pool: MySqlPool) {
    use kinovna_extensions::metadata::{
        ImageRef, ItemMetadata, MetadataCandidate, MetadataProvider, SearchQuery,
    };
    use kinovna_extensions::types::{ExternalId, ItemKind, Lang};
    use kinovna_extensions::{ExtError, ExtResult, async_trait};
    use std::sync::Arc;

    struct FakeImdb;

    fn imdb(id: &str) -> ExternalId {
        ExternalId {
            provider: "imdb".into(),
            kind: ItemKind::Movie,
            id: id.into(),
        }
    }

    #[async_trait]
    impl MetadataProvider for FakeImdb {
        fn id(&self) -> &str {
            "imdb"
        }
        fn name(&self) -> &str {
            "IMDb"
        }
        fn supports(&self) -> &[ItemKind] {
            &[ItemKind::Movie]
        }
        // the single title of the source (the real plugin searches the index regardless of diacritics)
        async fn search(&self, _q: &SearchQuery) -> ExtResult<Vec<MetadataCandidate>> {
            let all = [("tt0000001", "Jiný film", 2005)];
            Ok(all
                .iter()
                .map(|(id, title, year)| MetadataCandidate {
                    external_id: imdb(id),
                    title: (*title).into(),
                    original_title: None,
                    year: Some(*year),
                    overview: None,
                    poster_url: None,
                })
                .collect())
        }
        async fn fetch(&self, id: &ExternalId, _lang: &Lang) -> ExtResult<ItemMetadata> {
            if id.id != "tt0000001" {
                return Err(ExtError::NotFound);
            }
            Ok(ItemMetadata {
                external_id: id.clone(),
                kind: ItemKind::Movie,
                title: "Jiný film".into(),
                original_title: Some("Another Film".into()),
                year: Some(2005),
                overview: Some("Jen na IMDb".into()),
                runtime_minutes: Some(90),
                genres: vec!["Drama".into()],
                other_ids: Vec::new(),
                seasons: Vec::new(),
                age_rating: None,
                adult: false,
                rating: Some(7.1),
                rating_votes: Some(1234),
                credits: Vec::new(),
            })
        }
        async fn images(&self, _id: &ExternalId) -> ExtResult<Vec<ImageRef>> {
            Ok(Vec::new())
        }
        async fn check(
            &self,
            _s: &dyn kinovna_extensions::host::SettingsView,
        ) -> ExtResult<String> {
            Ok("ok".into())
        }
    }

    let server = tmdb().await;
    let app = TestApp::with_tmdb_and(pool, &server.uri(), |b| b.metadata(Arc::new(FakeImdb))).await;
    let admin = admin(&app).await;

    let sources = app
        .get("/api/v1/admin/metadata/sources", Some(&admin))
        .await
        .body;
    let ids: Vec<&str> = sources
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.starts_with(&["tmdb"]) && ids.contains(&"imdb"),
        "{sources}"
    );

    // manual search in the chosen source
    let found = app
        .get(
            "/api/v1/admin/tmdb/search?q=jin%C3%BD&kind=movie&provider=imdb",
            Some(&admin),
        )
        .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.raw);
    assert_eq!(found.body[0]["provider"], "imdb");
    assert_eq!(found.body[0]["external_id"], "tt0000001");

    // a title only from IMDb; the second time the existing one is returned
    let body = json!({ "kind": "movie", "provider": "imdb", "external_id": "tt0000001" });
    let res = app
        .post("/api/v1/admin/items", Some(&admin), body.clone())
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["title"], "Jiný film");
    assert_eq!(res.body["tmdb_id"], Value::Null);
    let id = res.body["id"].as_str().unwrap().to_owned();
    let again = app.post("/api/v1/admin/items", Some(&admin), body).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.raw);
    assert_eq!(again.body["id"], id.as_str());
    // search shows it as a library title
    let found = app
        .get(
            "/api/v1/admin/tmdb/search?q=jin%C3%BD&kind=movie&provider=imdb",
            Some(&admin),
        )
        .await;
    assert_eq!(found.body[0]["existing_item_id"], id.as_str());
    // the refresh goes from IMDb (a title without TMDB used to be skipped)
    kinovna_api::services::library::refresh(&app.state, id.parse().unwrap())
        .await
        .unwrap();
    assert_eq!(detail(&app, &admin, &id).await["title"], "Jiný film");
    // the Refresh metadata button (API) works even without a TMDB ID: the title has an ID at its source
    let res = app
        .post(
            &format!("/api/v1/admin/items/{id}/refresh"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);

    // scan: TMDB does not know it, IMDb does → it is added automatically
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, rest of the test skipped");
        return;
    }
    let (root_id, dir) = add_root(&app, &admin).await;
    let folder = dir.join("Movies/Jiny film (2005)");
    std::fs::create_dir_all(&folder).unwrap();
    generate_mkv(&folder.join("Jiny film (2005).mkv"));
    let uri = format!("/api/v1/admin/roots/{root_id}/scan");
    app.post(&uri, Some(&admin), json!({})).await;
    let mut status = Value::Null;
    for _ in 0..300 {
        status = app.get(&uri, Some(&admin)).await.body;
        if status["running"] == false {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(status["imported"], 1, "{status}");
    let versions = detail(&app, &admin, &id).await["versions"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(versions, 1, "the file belongs to the IMDb title");
}

/// "Identify again": a finding in the queue that can be recognized unambiguously is added without a scan.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn identify_again_adds_clear_found_files(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let server = tmdb().await;
    let app = TestApp::with_tmdb(pool, &server.uri()).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let folder = dir.join("Movies/Duna (2021)");
    std::fs::create_dir_all(&folder).unwrap();
    generate_mkv(&folder.join("Duna (2021).mkv"));
    // a finding from before (e.g. when TMDB was unavailable), without a suggestion
    kinovna_db::pending::insert(
        app.state.db(),
        &kinovna_db::pending::NewPending {
            id: uuid::Uuid::now_v7(),
            root_id: root_id.parse().unwrap(),
            rel_path: "Movies/Duna (2021)/Duna (2021).mkv",
            size: 1000,
            detected_at: time::OffsetDateTime::now_utc(),
            parsed: None,
            suggested_tmdb: None,
            moved_file_id: None,
        },
    )
    .await
    .unwrap();

    let res = app
        .post(
            "/api/v1/admin/tasks/identify_found/run",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    let mut queue = Value::Null;
    for _ in 0..200 {
        queue = app.get("/api/v1/admin/pending", Some(&admin)).await.body;
        if queue.as_array().is_some_and(Vec::is_empty) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(queue, json!([]), "the finding was added to the library");
    let movies = app.get("/api/v1/items?kind=movie", Some(&admin)).await.body;
    assert_eq!(movies["items"][0]["title"], "Duna", "{movies}");
}
