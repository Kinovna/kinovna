//! S7 integration tests: subtitles for clients (WebVTT from an embedded track and from an external SRT in CP1250),
//! subtitles from an extension (`SubtitleProvider`) and a compatible audio sidecar (`gen_audio`).

mod common;

use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use kinovna_extensions::subtitle::{SubtitleCandidate, SubtitleFile, SubtitleProvider};
use kinovna_extensions::types::{FileRef, ItemRef, Lang};
use kinovna_extensions::{ExtResult, async_trait};
use serde_json::{Value, json};
use sqlx::MySqlPool;

const CZECH: &str = "Příliš žluťoučký kůň úpěl ďábelské ódy";

fn cp1250_srt() -> Vec<u8> {
    let srt = format!("1\r\n00:00:00,100 --> 00:00:00,900\r\n{CZECH}\r\n");
    encoding_rs::WINDOWS_1250.encode(&srt).0.into_owned()
}

/// Subtitles from an extension (in CP1250, as they often are on Czech servers).
struct FakeSubs;

#[async_trait]
impl SubtitleProvider for FakeSubs {
    fn id(&self) -> &str {
        "fake-subs"
    }
    async fn search(
        &self,
        item: &ItemRef,
        file: &FileRef,
        langs: &[Lang],
    ) -> ExtResult<Vec<SubtitleCandidate>> {
        assert_eq!(item.title, "Film");
        assert_eq!(file.file_name.as_deref(), Some("Film.2020.mkv"));
        Ok(langs
            .iter()
            .map(|l| SubtitleCandidate {
                provider: String::new(),
                id: format!("sub-{}", l.as_str()),
                lang: l.clone(),
                title: format!("Film.2020.{}", l.as_str()),
                format: "srt".into(),
                is_forced: false,
                is_sdh: false,
                release_match: l.as_str() == "cze",
            })
            .collect())
    }
    async fn download(&self, candidate: &SubtitleCandidate) -> ExtResult<SubtitleFile> {
        Ok(SubtitleFile {
            file_name: format!("{}.srt", candidate.title),
            format: candidate.format.clone(),
            lang: candidate.lang.clone(),
            data: cp1250_srt(),
        })
    }
}

/// A root with a movie and CP1250 subtitles next to it, an item and a confirmed version. Returns (admin, item, file).
async fn library_with_film(app: &TestApp) -> (String, String, String) {
    library_with_film_in(app, false).await
}

/// A library with a movie; `writable` = a root the server may write to (subtitles next to the video).
async fn library_with_film_in(app: &TestApp, writable: bool) -> (String, String, String) {
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(&dir).unwrap();
    generate_mkv(&dir.join("Film.2020.mkv"));
    std::fs::write(dir.join("Film.2020.cs.srt"), cp1250_srt()).unwrap();
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy(), "writable": writable }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Film" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let previews = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(&admin),
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": "Film.2020.mkv" }] }),
        )
        .await;
    let res = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/commit"),
            Some(&admin),
            json!({ "sources": [{
                "preview_id": previews.body[0]["preview_id"],
                "external_tracks": [{ "type": "local", "root_id": root, "rel_path": "Film.2020.cs.srt",
                                      "language": "cze", "title": "Čeština (CP1250)" }]
            }] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let file = res.body[0]["file_id"].as_str().unwrap().to_owned();
    (admin, item, file)
}

/// A device with HLS only: subtitles are not embedded but an external file.
async fn hls_only_device(app: &TestApp, admin: &str, audio: Value) {
    let device = app.get("/api/v1/me", Some(admin)).await.body["device_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let caps = format!("/api/v1/devices/{device}/capabilities");
    let mut profile = app.get(&caps, Some(admin)).await.body["profile"].clone();
    profile["delivery"] = json!({ "direct": false, "hls": true });
    profile["audio"] = audio;
    assert_eq!(
        app.put(&caps, Some(admin), profile).await.status,
        StatusCode::OK
    );
}

async fn plan(app: &TestApp, admin: &str, body: Value) -> Value {
    let res = app.post("/api/v1/playback/plan", Some(admin), body).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    res.body
}

async fn fetch_text(app: &TestApp, url: &str) -> (StatusCode, String, String) {
    let (status, headers, body) = app.raw(Method::GET, url, &[]).await;
    let content_type = headers
        .get("content-type")
        .map(|v| v.to_str().unwrap().to_owned())
        .unwrap_or_default();
    (status, content_type, String::from_utf8(body).unwrap())
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn subtitles_are_served_as_utf8_webvtt(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let (admin, item, _) = library_with_film(&app).await;
    hls_only_device(
        &app,
        &admin,
        json!([{ "codec": "eac3", "max_channels": 6 }]),
    )
    .await;

    let plan = plan(
        &app,
        &admin,
        json!({ "media_item_id": item, "subtitle": "off" }),
    )
    .await;
    let subs = plan["subtitles"].as_array().unwrap();
    assert_eq!(subs.len(), 2, "{plan}");
    for s in subs {
        assert_eq!(s["delivery"], "external", "{s}");
        assert_eq!(s["format"], "webvtt");
        assert!(s["url"].as_str().unwrap().contains(".vtt?uid="), "{s}");
    }

    // an embedded SRT track → WebVTT
    let embedded = subs
        .iter()
        .find(|s| s["id"].as_str().unwrap().starts_with("emb_"))
        .unwrap();
    let (status, content_type, vtt) = fetch_text(&app, embedded["url"].as_str().unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{vtt}");
    assert!(content_type.starts_with("text/vtt"));
    assert!(vtt.starts_with("WEBVTT"), "{vtt}");
    assert!(vtt.contains("Ahoj světe"), "{vtt}");

    // an external SRT in CP1250 → WebVTT in UTF-8 (the second time from the cache)
    let external = subs
        .iter()
        .find(|s| s["id"].as_str().unwrap().starts_with("ext_"))
        .unwrap();
    assert_eq!(external["language"], "cze");
    let url = external["url"].as_str().unwrap();
    for _ in 0..2 {
        let (status, _, vtt) = fetch_text(&app, url).await;
        assert_eq!(status, StatusCode::OK, "{vtt}");
        assert!(vtt.starts_with("WEBVTT"), "{vtt}");
        assert!(vtt.contains(CZECH), "{vtt}");
    }
    let cached = std::fs::read_dir(app.dir.path().join("cache").join("subs"))
        .unwrap()
        .count();
    assert_eq!(cached, 2);

    // ASS for clients that render it (the same signature is not valid for another extension)
    let ass_path = url.split('?').next().unwrap().replace(".vtt", ".ass");
    let (status, _, _) = fetch_text(&app, &ass_path).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let res = app.get(&ass_path, Some(&admin)).await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(res.raw.contains("[Script Info]"), "{}", res.raw);
    assert!(res.raw.contains(CZECH));

    // the signature is bound to the track
    let forged = url.replace(
        external["id"].as_str().unwrap(),
        embedded["id"].as_str().unwrap(),
    );
    assert_eq!(fetch_text(&app, &forged).await.0, StatusCode::FORBIDDEN);
    assert_eq!(
        app.get("/api/v1/subtitles/ext_nope.vtt", Some(&admin))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn generated_audio_replaces_transcoding(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let (admin, item, file) = library_with_film(&app).await;
    // the device can only do EAC3: the AAC track (index 2) does not play without a sidecar
    hls_only_device(
        &app,
        &admin,
        json!([{ "codec": "eac3", "max_channels": 6 }]),
    )
    .await;
    let request = json!({ "media_item_id": item, "audio_stream": 2 });
    let before = plan(&app, &admin, request.clone()).await;
    assert_ne!(before["method"], "remux", "{before}");
    assert_eq!(before["audio_options"][1]["playable"], "no");

    let generate = format!("/api/v1/admin/files/{file}/generate-audio");
    let res = app
        .post(&generate, Some(&admin), json!({ "stream_index": 0 }))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "video stream");
    let res = app
        .post(&generate, Some(&admin), json!({ "stream_index": 2 }))
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    assert!(res.body["job_id"].is_string());
    // the same job is not enqueued twice
    let res = app
        .post(&generate, Some(&admin), json!({ "stream_index": 2 }))
        .await;
    assert!(res.body["job_id"].is_null());

    assert!(
        kinovna_api::services::jobs::process_next(&app.state)
            .await
            .unwrap()
    );
    let jobs = app.get("/api/v1/admin/jobs", Some(&admin)).await;
    let job = jobs
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["kind"] == "gen_audio")
        .unwrap();
    assert_eq!(job["status"], "done", "{job}");
    assert_eq!(job["progress"], 1.0);

    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    let tracks = detail.body["versions"][0]["external_tracks"]
        .as_array()
        .unwrap()
        .clone();
    let sidecar = tracks.iter().find(|t| t["kind"] == "audio").unwrap();
    assert_eq!(sidecar["source"], "generated");
    assert_eq!(sidecar["codec"], "eac3");
    assert_eq!(sidecar["derived_from_stream"], 2);
    let mka = app
        .dir
        .path()
        .join("audio")
        .join(format!("{}_2.mka", file.replace('-', "")));
    assert!(std::fs::metadata(&mka).unwrap().len() > 0);

    let after = plan(&app, &admin, request).await;
    assert_eq!(after["method"], "remux", "{after}");
    assert_eq!(after["audio"]["mode"], "generated", "{after}");
    let res = app
        .post(&generate, Some(&admin), json!({ "stream_index": 2 }))
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // removing the sidecar also deletes the file
    let res = app
        .call(
            Method::DELETE,
            &format!(
                "/api/v1/admin/external-tracks/{}",
                sidecar["id"].as_str().unwrap()
            ),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert!(!mka.exists());
    let again = plan(
        &app,
        &admin,
        json!({ "media_item_id": item, "audio_stream": 2 }),
    )
    .await;
    assert_eq!(again["method"], before["method"]);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn subtitles_from_extension(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::with_extensions(pool, |b| b.subtitles(Arc::new(FakeSubs))).await;
    let (admin, item, file) = library_with_film(&app).await;

    let res = app
        .get("/api/v1/admin/subtitle-providers", Some(&admin))
        .await;
    assert_eq!(res.body["providers"], json!(["fake-subs"]));
    let res = app
        .get(
            &format!("/api/v1/admin/files/{file}/subtitles/search?lang=slo,cze"),
            Some(&admin),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let found = res.body.as_array().unwrap().clone();
    assert_eq!(found.len(), 2);
    assert_eq!(found[0]["lang"], "cze", "release match first");
    assert_eq!(found[0]["provider"], "fake-subs");

    let res = app
        .post(
            &format!("/api/v1/admin/files/{file}/subtitles"),
            Some(&admin),
            found[0].clone(),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let track_ref = res.body["track_ref"].as_str().unwrap().to_owned();
    assert_eq!(res.body["language"], "cze");

    // stored in UTF-8 and available in the plan as the chosen subtitles
    let res = app
        .get(&format!("/api/v1/subtitles/{track_ref}.vtt"), Some(&admin))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(res.raw.contains(CZECH), "{}", res.raw);
    hls_only_device(
        &app,
        &admin,
        json!([{ "codec": "eac3", "max_channels": 6 }]),
    )
    .await;
    let plan = plan(
        &app,
        &admin,
        json!({ "media_item_id": item, "subtitle": track_ref }),
    )
    .await;
    let selected: Vec<_> = plan["subtitles"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["selected"] == true)
        .collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["id"], track_ref.as_str());

    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    let from_ext = detail.body["versions"][0]["external_tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["source"] == "provider")
        .cloned()
        .unwrap();
    assert_eq!(from_ext["provider"], "fake-subs");

    // a regular user does not search for subtitles
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let res = app
        .get(
            &format!("/api/v1/admin/files/{file}/subtitles/search"),
            Some(&user),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn subtitles_next_to_existing_file_can_be_attached(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let (admin, item, file) = library_with_film(&app).await;
    // subtitles added to the folder only after the movie was added
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::write(dir.join("Film.2020.sk.forced.srt"), cp1250_srt()).unwrap();

    let res = app
        .get(
            &format!("/api/v1/admin/files/{file}/external-candidates"),
            Some(&admin),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let found = res.body.as_array().unwrap().clone();
    // attached Czech subtitles are not offered again
    assert_eq!(found.len(), 1, "{}", res.raw);
    assert_eq!(found[0]["language"], "slo");
    assert_eq!(found[0]["is_forced"], true);

    let res = app
        .post(
            &format!("/api/v1/admin/files/{file}/external-tracks"),
            Some(&admin),
            json!({ "tracks": [{ "type": "local", "root_id": found[0]["root_id"], "rel_path": found[0]["rel_path"],
                                  "language": "slo", "forced": true }] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["external_tracks"].as_array().unwrap().len(), 2);
    let res = app
        .get(
            &format!("/api/v1/admin/files/{file}/external-candidates"),
            Some(&admin),
        )
        .await;
    assert_eq!(res.body, json!([]));
    let res = app
        .post(
            &format!("/api/v1/admin/files/{file}/external-tracks"),
            Some(&admin),
            json!({ "tracks": [] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    let plan = plan(&app, &admin, json!({ "media_item_id": item })).await;
    assert_eq!(plan["subtitles"].as_array().unwrap().len(), 3, "{plan}");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn subtitles_next_to_file_are_synced_automatically(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let (admin, item, _) = library_with_film(&app).await;
    let dir = app.dir.path().join("media").join("Knihovna");
    // without a language in the name: the language is detected from the text
    let added = dir.join("Film.2020.srt");
    let czech = format!(
        "{}\n",
        "Dlouho jsem tě tu neviděla, řekni mi proč. ".repeat(20)
    );
    std::fs::write(
        &added,
        format!("1\n00:00:01,000 --> 00:00:02,000\n{czech}\n"),
    )
    .unwrap();

    let externals = |body: &Value| {
        body["versions"][0]["external_tracks"]
            .as_array()
            .unwrap()
            .clone()
    };
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    let tracks = externals(&detail.body);
    assert_eq!(tracks.len(), 2, "{}", detail.raw);
    let auto = tracks.iter().find(|t| t["title"].is_null()).unwrap();
    assert_eq!(auto["language"], "cze");
    assert_eq!(auto["source"], "library");

    // the plan offers it immediately
    let plan = plan(&app, &admin, json!({ "media_item_id": item })).await;
    assert_eq!(plan["subtitles"].as_array().unwrap().len(), 3);

    // a deleted file is detached, others stay
    std::fs::remove_file(&added).unwrap();
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    let tracks = externals(&detail.body);
    assert_eq!(tracks.len(), 1);
    assert_eq!(tracks[0]["title"], "Čeština (CP1250)");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn subtitles_upload_and_browse(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let (admin, item, file) = library_with_film(&app).await;

    // upload from a computer: CP1250 without a language → UTF-8, language from the text
    let srt = format!(
        "1\r\n00:00:00,100 --> 00:00:00,900\r\n{}\r\n",
        CZECH.repeat(3)
    );
    let body = encoding_rs::WINDOWS_1250.encode(&srt).0.into_owned();
    let upload = format!("/api/v1/admin/files/{file}/subtitles/upload?name=Moje%20titulky.srt");
    let res = app
        .send_bytes(
            Method::POST,
            &upload,
            &admin,
            "application/octet-stream",
            body,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["language"], "cze");
    let track_ref = res.body["track_ref"].as_str().unwrap().to_owned();
    let vtt = app
        .get(&format!("/api/v1/subtitles/{track_ref}.vtt"), Some(&admin))
        .await;
    assert!(vtt.raw.contains(CZECH), "{}", vtt.raw);
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    let uploaded = detail.body["versions"][0]["external_tracks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["source"] == "upload")
        .cloned()
        .unwrap();
    assert_eq!(uploaded["title"], "Moje titulky.srt");

    let bad = format!("/api/v1/admin/files/{file}/subtitles/upload?name=film.mkv");
    let res = app
        .send_bytes(
            Method::POST,
            &bad,
            &admin,
            "application/octet-stream",
            b"x".to_vec(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);

    // browsing a folder: subtitles instead of videos
    let root = app.get("/api/v1/admin/roots", Some(&admin)).await.body[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let names = |body: &Value| -> Vec<String> {
        body["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let res = app
        .get(
            &format!("/api/v1/admin/roots/{root}/browse?files=tracks"),
            Some(&admin),
        )
        .await;
    assert_eq!(names(&res.body), vec!["Film.2020.cs.srt"], "{}", res.raw);
    let res = app
        .get(&format!("/api/v1/admin/roots/{root}/browse"), Some(&admin))
        .await;
    assert_eq!(names(&res.body), vec!["Film.2020.mkv"]);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn uploaded_subtitles_go_next_to_the_video(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let (admin, item, file) = library_with_film_in(&app, true).await;
    let dir = app.dir.path().join("media").join("Knihovna");
    let srt = format!(
        "1\r\n00:00:00,100 --> 00:00:00,900\r\n{}\r\n",
        CZECH.repeat(3)
    );
    let upload = format!("/api/v1/admin/files/{file}/subtitles/upload?name=Moje.srt");
    let mut ids = Vec::new();
    // two Czech subtitles: the second gets a number, nothing is overwritten
    for _ in 0..2 {
        let res = app
            .send_bytes(
                Method::POST,
                &upload,
                &admin,
                "application/octet-stream",
                srt.clone().into_bytes(),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
        ids.push(res.body["id"].as_str().unwrap().to_owned());
    }
    // named as in Jellyfin, next to the video
    assert!(dir.join("Film.2020.cze.srt").is_file());
    assert!(dir.join("Film.2020.cze.2.srt").is_file());
    // the item detail does not duplicate them (the sync of files next to the video knows them)
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await;
    let tracks = detail.body["versions"][0]["external_tracks"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(
        tracks.iter().filter(|t| t["source"] == "upload").count(),
        2,
        "{}",
        detail.raw
    );
    assert_eq!(tracks.len(), 3, "{}", detail.raw);
    // removing a track also deletes the file the server created
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/external-tracks/{}", ids[1]),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    assert!(!dir.join("Film.2020.cze.2.srt").exists());
    assert!(dir.join("Film.2020.cze.srt").is_file());
}
