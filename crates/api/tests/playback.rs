//! S5 integration tests: capability profiles, the playback plan and direct stream with Range
//! (a local file, HTTP proxy and redirect, a file with an encrypted header).

mod common;

use axum::http::{Method, StatusCode, header};
use common::{FileServer, TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer};

struct Library {
    app: TestApp,
    admin: String,
    root_id: String,
    dir: std::path::PathBuf,
}

async fn library(pool: MySqlPool) -> Library {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(&dir).unwrap();
    let res = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let root_id = res.body["id"].as_str().unwrap().to_owned();
    Library {
        app,
        admin,
        root_id,
        dir,
    }
}

impl Library {
    /// Creates a movie and adds a source to it. Returns `(item_id, file_id)`.
    async fn add(&self, title: &str, source: Value) -> (String, String) {
        let item = self
            .app
            .post(
                "/api/v1/admin/items",
                Some(&self.admin),
                json!({ "kind": "movie", "title": title }),
            )
            .await;
        assert!(item.status.is_success(), "{}", item.raw);
        let item_id = item.body["id"].as_str().unwrap().to_owned();
        let previews = self
            .app
            .post(
                &format!("/api/v1/admin/items/{item_id}/sources/analyze"),
                Some(&self.admin),
                json!({ "sources": [source] }),
            )
            .await;
        assert_eq!(previews.body[0]["ok"], true, "{}", previews.raw);
        let res = self
            .app
            .post(
                &format!("/api/v1/admin/items/{item_id}/sources/commit"),
                Some(&self.admin),
                json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"] }] }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
        (item_id, res.body[0]["file_id"].as_str().unwrap().to_owned())
    }

    async fn plan(&self, token: &str, body: Value) -> Value {
        let res = self
            .app
            .post("/api/v1/playback/plan", Some(token), body)
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
        res.body
    }

    async fn get(
        &self,
        uri: &str,
        headers: &[(&str, &str)],
    ) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
        self.app.raw(Method::GET, uri, headers).await
    }
}

fn header_str(h: &axum::http::HeaderMap, name: header::HeaderName) -> &str {
    h.get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn device_capabilities(pool: MySqlPool) {
    let lib = library(pool).await;
    let me = lib.app.get("/api/v1/me", Some(&lib.admin)).await;
    let device = me.body["device_id"].as_str().unwrap().to_owned();
    let uri = format!("/api/v1/devices/{device}/capabilities");

    let res = lib.app.get(&uri, Some(&lib.admin)).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["origin"], "builtin");
    assert_eq!(res.body["platform"], "web");
    assert_eq!(res.body["profile"]["player"], "movi");

    // the admin manually removes DTS
    let mut profile = res.body["profile"].clone();
    let audio: Vec<Value> = profile["audio"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|a| a["codec"] != "dts")
        .cloned()
        .collect();
    profile["audio"] = Value::Array(audio);
    let res = lib.app.put(&uri, Some(&lib.admin), profile.clone()).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["origin"], "device");
    assert!(!res.raw.contains("\"dts\""));

    let mut invalid = profile.clone();
    invalid["delivery"] = json!({ "direct": false, "hls": false });
    let res = lib.app.put(&uri, Some(&lib.admin), invalid).await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);

    // platform default profile from settings
    let res = lib
        .app
        .call(Method::DELETE, &uri, Some(&lib.admin), None)
        .await;
    assert_eq!(res.body["origin"], "builtin");
    let mut custom = profile.clone();
    custom["player"] = json!("custom");
    let res = lib
        .app
        .put(
            "/api/v1/admin/settings",
            Some(&lib.admin),
            json!({ "values": { "devices.default_profiles": { "web": custom } } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let res = lib.app.get(&uri, Some(&lib.admin)).await;
    assert_eq!(res.body["origin"], "settings");
    assert_eq!(res.body["profile"]["player"], "custom");
    let res = lib
        .app
        .put(
            "/api/v1/admin/settings",
            Some(&lib.admin),
            json!({ "values": { "devices.default_profiles": { "toaster": custom } } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);

    // a regular user does not see another's device
    let user = token(
        &lib.app.create_user(&lib.admin, "divak").await,
        "access_token",
    );
    assert_eq!(
        lib.app.get(&uri, Some(&user)).await.status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn direct_play_of_local_file(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let lib = library(pool).await;
    let file_path = lib.dir.join("Film.2020.mkv");
    generate_mkv(&file_path);
    let bytes = std::fs::read(&file_path).unwrap();
    let (item, file) = lib
        .add(
            "Film",
            json!({ "type": "local", "root_id": lib.root_id, "rel_path": "Film.2020.mkv" }),
        )
        .await;

    let plan = lib.plan(&lib.admin, json!({ "media_item_id": item })).await;
    assert_eq!(plan["method"], "direct", "{plan}");
    assert_eq!(plan["media_file_id"], file.as_str());
    assert_eq!(plan["audio"]["output_codec"], "eac3");
    assert_eq!(plan["audio"]["language"], "cze");
    assert_eq!(plan["subtitles"][0]["delivery"], "embedded");
    assert_eq!(plan["subtitles"][0]["available"], true);
    // without settings only forced subtitles (the file has full Czech) → none
    assert_eq!(plan["subtitles"][0]["selected"], false);

    // default languages and subtitles in the user's profile
    let prefs = "/api/v1/me/track-preferences";
    assert_eq!(
        lib.app.get(prefs, Some(&lib.admin)).await.body["subtitle_mode"],
        "forced"
    );
    let set = |body: serde_json::Value| lib.app.put(prefs, Some(&lib.admin), body);
    let res = set(
        json!({ "audio_languages": ["xx1"], "subtitle_languages": [], "subtitle_mode": "always" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    let res = set(json!({ "audio_languages": [], "subtitle_languages": ["cs", "cze"], "subtitle_mode": "always" })).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(
        res.body["subtitle_languages"],
        json!(["cze"]),
        "unified codes without duplicates"
    );
    let selected = |plan: &serde_json::Value| plan["subtitles"][0]["selected"] == true;
    assert!(
        selected(&lib.plan(&lib.admin, json!({ "media_item_id": item })).await),
        "always"
    );
    // foreign audio: understands Czech → no subtitles; understands only English → Czech subtitles
    set(json!({ "audio_languages": ["cs"], "subtitle_languages": ["cs"], "subtitle_mode": "foreign" })).await;
    assert!(!selected(
        &lib.plan(&lib.admin, json!({ "media_item_id": item })).await
    ));
    set(json!({ "audio_languages": ["en"], "subtitle_languages": ["cs"], "subtitle_mode": "foreign" })).await;
    let foreign = lib.plan(&lib.admin, json!({ "media_item_id": item })).await;
    // the English track is commentary, the Czech one plays, which they "do not understand"
    assert_eq!(foreign["audio"]["language"], "cze");
    assert!(selected(&foreign));
    // a manual choice in the player takes precedence
    assert!(!selected(
        &lib.plan(
            &lib.admin,
            json!({ "media_item_id": item, "subtitle": "off" })
        )
        .await
    ));
    // the default settings state is not stored
    let res =
        set(json!({ "audio_languages": [], "subtitle_languages": [], "subtitle_mode": "forced" }))
            .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(!selected(
        &lib.plan(&lib.admin, json!({ "media_item_id": item })).await
    ));
    let url = plan["url"].as_str().unwrap();
    assert!(url.starts_with(&format!("/api/v1/stream/{file}?uid=")));

    // Range
    let (status, h, body) = lib.get(url, &[("range", "bytes=100-199")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &bytes[100..200]);
    assert_eq!(header_str(&h, header::CONTENT_TYPE), "video/x-matroska");
    assert_eq!(
        header_str(&h, header::CONTENT_RANGE),
        format!("bytes 100-199/{}", bytes.len())
    );
    let etag = header_str(&h, header::ETAG).to_owned();

    // seek to the end
    let (status, _, body) = lib.get(url, &[("range", "bytes=-50")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &bytes[bytes.len() - 50..]);

    // HEAD
    let (status, h, body) = lib.app.raw(Method::HEAD, url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.is_empty());
    assert_eq!(
        header_str(&h, header::CONTENT_LENGTH),
        bytes.len().to_string()
    );
    assert_eq!(header_str(&h, header::ACCEPT_RANGES), "bytes");

    // If-Range: matching ETag → a slice, a different one → the whole file
    let (status, _, _) = lib
        .get(url, &[("range", "bytes=0-9"), ("if-range", &etag)])
        .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    let (status, _, body) = lib
        .get(url, &[("range", "bytes=0-9"), ("if-range", "\"jiny\"")])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body.len(), bytes.len());

    // without a signature, with a modified signature and for another file
    let bare = format!("/api/v1/stream/{file}");
    assert_eq!(lib.get(&bare, &[]).await.0, StatusCode::FORBIDDEN);
    let tampered = format!("{}x", url);
    assert_eq!(lib.get(&tampered, &[]).await.0, StatusCode::FORBIDDEN);
    let query = url.split_once('?').unwrap().1;
    let other = format!("/api/v1/stream/{}?{query}", uuid::Uuid::nil());
    assert_eq!(lib.get(&other, &[]).await.0, StatusCode::FORBIDDEN);

    // downloading the original
    let download = plan["download_url"].as_str().unwrap();
    let (status, h, body) = lib.get(download, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, bytes);
    assert!(
        header_str(&h, header::CONTENT_DISPOSITION)
            .starts_with("attachment; filename=\"Film.2020.mkv\"")
    );

    // the file overwritten with a larger version after analysis: size from disk, not from the DB (otherwise 416 at the end)
    let mut grown = bytes.clone();
    grown.extend_from_slice(&[7u8; 4096]);
    std::fs::write(&file_path, &grown).unwrap();
    let (status, h, body) = lib.get(url, &[("range", "bytes=-100")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &grown[grown.len() - 100..]);
    assert_eq!(
        header_str(&h, header::CONTENT_RANGE),
        format!(
            "bytes {}-{}/{}",
            grown.len() - 100,
            grown.len() - 1,
            grown.len()
        )
    );
    std::fs::write(&file_path, &bytes).unwrap();

    // a device without EAC3 and DTS → transcode to AC3 via HLS (the URL appears in S6)
    let device = lib.app.get("/api/v1/me", Some(&lib.admin)).await.body["device_id"].clone();
    let caps_uri = format!("/api/v1/devices/{}/capabilities", device.as_str().unwrap());
    let mut profile = lib.app.get(&caps_uri, Some(&lib.admin)).await.body["profile"].clone();
    profile["audio"] =
        json!([{ "codec": "ac3", "max_channels": 6 }, { "codec": "aac", "max_channels": 2 }]);
    assert_eq!(
        lib.app
            .put(&caps_uri, Some(&lib.admin), profile)
            .await
            .status,
        StatusCode::OK
    );
    let plan = lib
        .plan(
            &lib.admin,
            json!({ "media_item_id": item, "subtitle": "off" }),
        )
        .await;
    assert_eq!(plan["method"], "audio_transcode", "{plan}");
    assert_eq!(plan["audio"]["output_codec"], "ac3");
    // the conversion runs via an HLS session
    let session = plan["session_id"].as_str().expect("HLS session");
    assert!(
        plan["url"]
            .as_str()
            .unwrap()
            .starts_with(&format!("/api/v1/hls/{session}/master.m3u8?uid="))
    );
    assert!(
        plan["reasons"]
            .as_array()
            .unwrap()
            .contains(&json!("audio_codec_unsupported:eac3"))
    );
    assert!(
        plan["subtitles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["selected"] == false)
    );

    // a blocked user does not play even with a valid signature
    let user_tokens = lib.app.create_user(&lib.admin, "divak").await;
    let user = token(&user_tokens, "access_token");
    let user_plan = lib.plan(&user, json!({ "media_item_id": item })).await;
    let user_url = user_plan["url"].as_str().unwrap().to_owned();
    assert_eq!(
        lib.get(&user_url, &[("range", "bytes=0-0")]).await.0,
        StatusCode::PARTIAL_CONTENT
    );
    let user_id = user_url
        .split("uid=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap();
    let res = lib
        .app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{user_id}"),
            Some(&lib.admin),
            Some(json!({ "disabled": true })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(lib.get(&user_url, &[]).await.0, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn stream_of_encrypted_and_http_sources(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let lib = library(pool).await;
    let plain_path = lib.app.dir.path().join("plain.mkv");
    generate_mkv(&plain_path);
    let plain = std::fs::read(&plain_path).unwrap();

    // encrypted header: the client gets decrypted data
    let key = [0xa1u8, 0xb2, 0xc3, 0xd4];
    let mut encrypted: Vec<u8> = plain[..1024]
        .iter()
        .zip(key.iter().cycle())
        .map(|(b, k)| b ^ k)
        .collect();
    encrypted.extend_from_slice(&plain[1024..]);
    std::fs::write(lib.dir.join("Sifrovany.mkv"), &encrypted).unwrap();
    let (item, _) = lib
        .add(
            "Šifrovaný",
            json!({ "type": "local", "root_id": lib.root_id, "rel_path": "Sifrovany.mkv",
                    "transform": { "transform_id": "xor-header", "config": { "key": "a1b2c3d4", "length": 1024 } } }),
        )
        .await;
    let plan = lib.plan(&lib.admin, json!({ "media_item_id": item })).await;
    assert_eq!(plan["method"], "direct", "{plan}");
    let url = plan["url"].as_str().unwrap();
    let (status, _, body) = lib.get(url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, plain);
    // a slice across the boundary of the encrypted header
    let (status, _, body) = lib.get(url, &[("range", "bytes=1000-1100")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &plain[1000..=1100]);

    // HTTP source: proxy with Range
    let server = MockServer::start().await;
    Mock::given(path("/video/Film.mkv"))
        .respond_with(FileServer(plain.clone()))
        .mount(&server)
        .await;
    let source_url = format!("{}/video/Film.mkv", server.uri());
    let (item, file) = lib
        .add("Z odkazu", json!({ "type": "http", "url": source_url }))
        .await;
    let plan = lib.plan(&lib.admin, json!({ "media_item_id": item })).await;
    assert_eq!(plan["method"], "direct", "{plan}");
    let url = plan["url"].as_str().unwrap();
    let (status, h, body) = lib.get(url, &[("range", "bytes=2000-2999")]).await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert_eq!(body, &plain[2000..3000]);
    assert!(
        !format!("{h:?}").contains(&server.uri()),
        "the client does not see the original URL"
    );

    // redirect
    let res = lib
        .app
        .put(
            &format!("/api/v1/admin/files/{file}"),
            Some(&lib.admin),
            json!({ "delivery_mode": "redirect" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let (status, h, _) = lib.get(url, &[]).await;
    assert_eq!(status, StatusCode::FOUND);
    assert_eq!(header_str(&h, header::LOCATION), source_url);
    // a browser player (fetch): a foreign source without CORS could not read the redirect → proxy
    let (status, h, body) = lib
        .get(url, &[("sec-fetch-mode", "cors"), ("range", "bytes=0-9")])
        .await;
    assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    assert!(h.get(header::LOCATION).is_none());
    assert_eq!(body.len(), 10);
    // downloading always goes through the server
    let download = plan["download_url"].as_str().unwrap();
    let (status, _, body) = lib.get(download, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, plain);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn subtitle_style_per_user(pool: MySqlPool) {
    let lib = library(pool).await;
    let uri = "/api/v1/me/subtitle-style";
    let style = lib.app.get(uri, Some(&lib.admin)).await.body;
    assert_eq!(style["scale"], 1.0);
    assert_eq!(style["edge"], "outline");
    let res = lib
        .app
        .put(
            uri,
            Some(&lib.admin),
            json!({ "scale": 1.554, "color": "#FFF27A", "edge": "box", "position": 90, "bold": true }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["color"], "#fff27a");
    assert_eq!(res.body["scale"], 1.55);
    assert_eq!(lib.app.get(uri, Some(&lib.admin)).await.body, res.body);
    for bad in [
        json!({ "scale": 4.0 }),
        json!({ "color": "red" }),
        json!({ "position": 20 }),
    ] {
        let res = lib.app.put(uri, Some(&lib.admin), bad.clone()).await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}");
    }
    // a missing field = default values, the default state is deleted
    let res = lib.app.put(uri, Some(&lib.admin), json!({})).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["color"], "#ffffff");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn expired_access_blocks_playback(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let lib = library(pool).await;
    generate_mkv(&lib.dir.join("Film.2020.mkv"));
    let (item, _) = lib
        .add(
            "Film",
            json!({ "type": "local", "root_id": lib.root_id, "rel_path": "Film.2020.mkv" }),
        )
        .await;
    let url = lib.plan(&lib.admin, json!({ "media_item_id": item })).await["url"]
        .as_str()
        .unwrap()
        .to_owned();
    let me = lib.app.get("/api/v1/me", Some(&lib.admin)).await;
    assert!(me.body["access"].is_null(), "{}", me.raw);
    let user = format!(
        "/api/v1/admin/users/{}",
        me.body["user"]["id"].as_str().unwrap()
    );
    let set_access = |until: Value| {
        lib.app.call(
            Method::PATCH,
            &user,
            Some(&lib.admin),
            Some(json!({ "access_until": until })),
        )
    };

    // access expired yesterday: neither the plan nor the signed stream goes through
    let res = set_access(json!("2020-01-01T00:00:00Z")).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["access_until"], "2020-01-01T00:00:00Z");
    let res = lib
        .app
        .post(
            "/api/v1/playback/plan",
            Some(&lib.admin),
            json!({ "media_item_id": item }),
        )
        .await;
    assert_eq!(res.status, StatusCode::PAYMENT_REQUIRED, "{}", res.raw);
    assert_eq!(res.body["code"], "access_expired");
    let (status, _, _) = lib.get(&url, &[]).await;
    assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
    let me = lib.app.get("/api/v1/me", Some(&lib.admin)).await;
    assert_eq!(me.body["access"]["expired"], true, "{}", me.raw);

    // without an access date unrestricted again
    let res = set_access(Value::Null).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(res.body["access_until"].is_null());
    lib.plan(&lib.admin, json!({ "media_item_id": item })).await;
    let (status, _, _) = lib.get(&url, &[]).await;
    assert_eq!(status, StatusCode::OK);
}
