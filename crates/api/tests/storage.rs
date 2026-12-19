//! S3 integration tests: storage roots, browsing, transformation rules, the internal
//! source endpoint and analysis of a file with an encrypted header.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use kinovna_api::services::{analysis, sources};
use kinovna_builtin_transforms::{encode_padded, xor};
use kinovna_db::media::{self as db_media, NewFile};
use kinovna_db::roots;
use kinovna_media::analysis::summary::badges;
use serde_json::{Value, json};
use sqlx::MySqlPool;
use uuid::Uuid;

const KEY_HEX: &str = "a1b2c3d4";
const KEY: [u8; 4] = [0xa1, 0xb2, 0xc3, 0xd4];

fn encrypt_xor(plain: &[u8], length: usize) -> Vec<u8> {
    let n = plain.len().min(length);
    let mut out = xor(&plain[..n], &KEY);
    out.extend_from_slice(&plain[n..]);
    out
}

fn encrypt_padded(plain: &[u8], length: usize) -> Vec<u8> {
    let mut out = encode_padded(&plain[..length], &KEY);
    out.extend_from_slice(&plain[length..]);
    out
}

async fn admin(app: &TestApp) -> String {
    token(&app.setup_admin().await, "access_token")
}

/// Adds the root `media/Filmy` and returns (id, path).
async fn add_root(app: &TestApp, admin: &str) -> (String, PathBuf) {
    let dir = app.dir.path().join("media").join("Filmy");
    std::fs::create_dir_all(dir.join("Duna (2021)")).unwrap();
    let res = app
        .post(
            "/api/v1/admin/roots",
            Some(admin),
            json!({ "name": "Filmy", "path": dir.to_string_lossy() }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    (res.body["id"].as_str().unwrap().to_owned(), dir)
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn roots_lifecycle(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (id, dir) = add_root(&app, &admin).await;

    // outside KINOVNA_MEDIA_BASE and a duplicate path
    let outside = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "x", "path": app.dir.path().to_string_lossy() }),
        )
        .await;
    assert_eq!(outside.status, StatusCode::UNPROCESSABLE_ENTITY);
    let dup = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "x", "path": dir.to_string_lossy() }),
        )
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);

    let list = app.get("/api/v1/admin/roots", Some(&admin)).await;
    let root = &list.body[0];
    assert_eq!(root["status"]["available"], true);
    assert_eq!(root["status"]["files"], 0);
    assert!(root["status"]["disk"]["total_bytes"].as_u64().unwrap() > 0);

    let renamed = app
        .put(
            &format!("/api/v1/admin/roots/{id}"),
            Some(&admin),
            json!({ "name": "Filmy 4K", "writable": true }),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.raw);
    assert_eq!(renamed.body["name"], "Filmy 4K");
    assert_eq!(renamed.body["writable"], true);
    // the write test file leaves nothing behind
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

    let deactivate = app
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/roots/{id}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(deactivate.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get("/api/v1/admin/roots", Some(&admin)).await.body[0]["active"],
        false
    );
    let delete = app
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/roots/{id}?permanent=true"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(delete.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get("/api/v1/admin/roots", Some(&admin)).await.body,
        json!([])
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn browsing_root_and_system(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (id, dir) = add_root(&app, &admin).await;
    std::fs::write(dir.join("Duna (2021)/Duna.2021.2160p.mkv"), b"x").unwrap();
    std::fs::write(dir.join("Duna (2021)/Duna.2021.cs.srt"), b"x").unwrap();
    std::fs::write(dir.join("Duna (2021)/.skryty.mkv"), b"x").unwrap();
    std::fs::write(dir.join("Příliš žluťoučký kůň.MP4"), b"x").unwrap();

    let res = app
        .get(&format!("/api/v1/admin/roots/{id}/browse"), Some(&admin))
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let names: Vec<&str> = res.body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Duna (2021)", "Příliš žluťoučký kůň.MP4"]);
    assert_eq!(res.body["parent"], Value::Null);

    let sub = app
        .get(
            &format!("/api/v1/admin/roots/{id}/browse?path=Duna%20(2021)"),
            Some(&admin),
        )
        .await;
    let entries = sub.body["entries"].as_array().unwrap();
    assert_eq!(
        entries.len(),
        1,
        "only video, without hidden files and subtitles"
    );
    assert_eq!(entries[0]["rel_path"], "Duna (2021)/Duna.2021.2160p.mkv");
    assert_eq!(entries[0]["in_library"], false);
    assert_eq!(sub.body["parent"], "");

    let traversal = app
        .get(
            &format!("/api/v1/admin/roots/{id}/browse?path=../.."),
            Some(&admin),
        )
        .await;
    assert_eq!(traversal.status, StatusCode::UNPROCESSABLE_ENTITY);
    let missing = app
        .get(
            &format!("/api/v1/admin/roots/{id}/browse?path=neni"),
            Some(&admin),
        )
        .await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let system = app.get("/api/v1/admin/system/browse", Some(&admin)).await;
    assert_eq!(system.status, StatusCode::OK, "{}", system.raw);
    assert_eq!(system.body["dirs"][0]["path"], "Filmy");
    let info = app.get("/api/v1/admin/system/info", Some(&admin)).await;
    assert_eq!(info.body["database"]["ok"], true);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn transform_rules_never_return_config(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (root_id, _) = add_root(&app, &admin).await;

    let transforms = app.get("/api/v1/admin/transforms", Some(&admin)).await;
    let ids: Vec<&str> = transforms
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["xor-header", "xor-header-padded"]);

    let secret_key = "deadbeefcafe";
    let created = app
        .post(
            "/api/v1/admin/transforms/rules",
            Some(&admin),
            json!({ "name": "Šifrovaný disk", "transform_id": "xor-header", "scope": "root", "scope_value": root_id,
                    "config": { "key": secret_key, "length": 512 } }),
        )
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.raw);
    assert!(!created.raw.contains(secret_key));
    let list = app
        .get("/api/v1/admin/transforms/rules", Some(&admin))
        .await;
    assert!(!list.raw.contains(secret_key));
    assert_eq!(list.body[0]["scope"], "root");

    let stored: Vec<u8> = sqlx::query_scalar("SELECT config FROM transform_rules")
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains(secret_key));

    let bad = app
        .post(
            "/api/v1/admin/transforms/rules",
            Some(&admin),
            json!({ "name": "x", "transform_id": "neni", "config": {} }),
        )
        .await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
    let bad_root = app
        .post(
            "/api/v1/admin/transforms/rules",
            Some(&admin),
            json!({ "name": "x", "transform_id": "xor-header", "scope": "root", "scope_value": Uuid::now_v7(), "config": {} }),
        )
        .await;
    assert_eq!(bad_root.status, StatusCode::UNPROCESSABLE_ENTITY);

    let id = created.body["id"].as_str().unwrap();
    let disabled = app
        .put(
            &format!("/api/v1/admin/transforms/rules/{id}"),
            Some(&admin),
            json!({ "enabled": false }),
        )
        .await;
    assert_eq!(disabled.body["enabled"], false);
    // an edit without config keeps the configuration
    let stored_after: Vec<u8> = sqlx::query_scalar("SELECT config FROM transform_rules")
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert_eq!(stored, stored_after);
}

/// S3 acceptance criterion: a file with an encrypted header is analyzed the same as an unencrypted one.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn encrypted_file_analyzes_like_original(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let plain_path = dir.join("Duna (2021)/original.mkv");
    generate_mkv(&plain_path);
    let plain = std::fs::read(&plain_path).unwrap();
    std::fs::write(dir.join("Duna (2021)/xor.mkv"), encrypt_xor(&plain, 1024)).unwrap();
    std::fs::write(
        dir.join("Duna (2021)/padded.mkv"),
        encrypt_padded(&plain, 1024),
    )
    .unwrap();

    let test = |rel: &'static str, extra: Value| {
        let mut body = json!({ "root_id": root_id, "rel_path": rel });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let app = &app;
        let admin = admin.clone();
        async move {
            app.post("/api/v1/admin/transforms/test", Some(&admin), body)
                .await
        }
    };

    let original = test("Duna (2021)/original.mkv", json!({})).await;
    assert_eq!(original.status, StatusCode::OK, "{}", original.raw);
    assert_eq!(original.body["ok"], true, "{}", original.raw);
    assert_eq!(original.body["transform_id"], Value::Null);
    assert_eq!(original.body["streams"].as_array().unwrap().len(), 4);
    assert_eq!(
        original.body["badges"],
        json!(["SD", "EAC3 5.1", "CZ · EN audio", "CZ subtitles"])
    );

    // without a transformation the encrypted file cannot be read
    let raw = test("Duna (2021)/xor.mkv", json!({})).await;
    assert_eq!(raw.body["ok"], false, "{}", raw.raw);

    // manual choice
    let manual = test(
        "Duna (2021)/xor.mkv",
        json!({ "transform_id": "xor-header", "config": { "key": KEY_HEX, "length": 1024 } }),
    )
    .await;
    assert_eq!(manual.body["ok"], true, "{}", manual.raw);
    assert_eq!(manual.body["transform_id"], "xor-header");

    // a variant changing the length
    let padded = test(
        "Duna (2021)/padded.mkv",
        json!({ "transform_id": "xor-header-padded", "config": { "key": KEY_HEX, "length": 1024 } }),
    )
    .await;
    assert_eq!(padded.body["ok"], true, "{}", padded.raw);
    assert_eq!(padded.body["size"], plain.len() + 16);
    assert_eq!(padded.body["plain_size"], plain.len());

    // MediaInfo gets the decrypted start of the file (does not need to read a URL): the same result
    for result in [&manual, &padded] {
        assert_eq!(
            result.body["warnings"], original.body["warnings"],
            "{}",
            result.raw
        );
        for field in ["container", "duration_ms", "streams", "badges"] {
            assert_eq!(result.body[field], original.body[field], "{field}");
        }
    }

    // a rule with automatic detection for the variant with a prefix
    let rule = app
        .post(
            "/api/v1/admin/transforms/rules",
            Some(&admin),
            json!({ "name": "Detekce", "transform_id": "xor-header-padded", "auto_detect": true,
                    "config": { "key": KEY_HEX, "length": 1024 } }),
        )
        .await;
    assert_eq!(rule.status, StatusCode::CREATED);
    let detected = test("Duna (2021)/padded.mkv", json!({})).await;
    assert_eq!(detected.body["transform_id"], "xor-header-padded");
    assert_eq!(detected.body["rule_id"], rule.body["id"]);
    assert_eq!(detected.body["streams"], original.body["streams"]);
    // the original is not used by the rule with detection
    assert_eq!(
        test("Duna (2021)/original.mkv", json!({})).await.body["transform_id"],
        Value::Null
    );

    // after the AES key rotation the rule configuration can still be decrypted
    let rotate = app
        .post("/api/v1/admin/settings/rotate/aes", Some(&admin), json!({}))
        .await;
    assert_eq!(rotate.status, StatusCode::NO_CONTENT);
    let after_rotation = test("Duna (2021)/padded.mkv", json!({})).await;
    assert_eq!(after_rotation.body["ok"], true, "{}", after_rotation.raw);

    // the analysis result of the encrypted file is stored in the DB with the same tracks
    let root = roots::get(app.state.db(), root_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let prepared = sources::prepare_local(&app.state, &root, "Duna (2021)/padded.mkv", None)
        .await
        .unwrap();
    let probe = analysis::run(&app.state, Arc::clone(&prepared.source), Some("padded.mkv"))
        .await
        .unwrap();
    let item_id = Uuid::now_v7();
    sqlx::query("INSERT INTO media_items (id, kind, title, created_at, updated_at) VALUES (?, 'movie', 'Duna', NOW(6), NOW(6))")
        .bind(item_id)
        .execute(app.state.db())
        .await
        .unwrap();
    let file_id = Uuid::now_v7();
    let mut tx = app.state.db().begin().await.unwrap();
    db_media::insert_file(
        &mut tx,
        &NewFile {
            added_at: None,
            id: file_id,
            media_item_id: item_id,
            source_kind: "local".into(),
            root_id: Some(root.id),
            rel_path: Some("Duna (2021)/padded.mkv".into()),
            url: None,
            http_headers: None,
            delivery_mode: "proxy".into(),
            supports_range: true,
            source_config: None,
            etag: None,
            transform_id: prepared.transform_id.clone(),
            transform_config: None,
            transform_rule_id: prepared.rule_id,
            label: None,
            size: prepared.info.size.map(|s| s as i64),
            plain_size: Some(prepared.source.plain_size().await.unwrap() as i64),
            mtime: None,
            quick_hash: None,
            container: probe.analysis.container.clone(),
            duration_ms: probe.analysis.duration_ms,
            bitrate: probe.analysis.bitrate,
            probe: probe.ffprobe.clone(),
            mediainfo: probe.mediainfo.clone(),
            summary: analysis::summary_row(&probe.summary),
            now: time::OffsetDateTime::now_utc(),
        },
    )
    .await
    .unwrap();
    db_media::replace_streams(
        &mut tx,
        file_id,
        &analysis::stream_rows(file_id, &probe.analysis),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let streams = db_media::streams(app.state.db(), file_id).await.unwrap();
    assert_eq!(streams.len(), 4);
    let eac3 = streams.iter().find(|s| s.codec == "eac3").unwrap();
    assert_eq!(
        (eac3.kind.as_str(), eac3.language.as_deref(), eac3.channels),
        ("audio", Some("cze"), Some(6))
    );
    assert!(streams.iter().any(|s| s.is_commentary));
    let summary = db_media::summary(app.state.db(), file_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary.best_audio.as_deref(), Some("EAC3 5.1"));
    assert_eq!(summary.audio_languages.0, ["cze", "eng"]);
    assert_eq!(
        badges(&probe.summary),
        ["SD", "EAC3 5.1", "CZ · EN audio", "CZ subtitles"]
    );

    // the file is now in the library
    let browse = app
        .get(
            &format!("/api/v1/admin/roots/{root_id}/browse?path=Duna%20(2021)"),
            Some(&admin),
        )
        .await;
    let padded_entry = browse.body["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "padded.mkv")
        .unwrap();
    assert_eq!(padded_entry["in_library"], true);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn internal_endpoint_requires_signature_and_serves_ranges(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (root_id, dir) = add_root(&app, &admin).await;
    let plain: Vec<u8> = (0..5000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("data.mkv"), encrypt_padded(&plain, 1024)).unwrap();
    let root = roots::get(app.state.db(), root_id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    let manual = sources::ManualTransform {
        transform_id: "xor-header-padded".into(),
        config: json!({ "key": KEY_HEX, "length": 1024 }),
    };
    let prepared = sources::prepare_local(&app.state, &root, "data.mkv", Some(manual))
        .await
        .unwrap();
    let registration = app.state.internal().register(prepared.source);
    let url = app
        .state
        .internal()
        .url(registration.id, app.state.secrets().current().hmac_key());
    let http = reqwest::Client::new();

    let full = http.get(&url).send().await.unwrap();
    assert_eq!(full.status(), 200);
    assert_eq!(full.headers()["content-length"], "5000");
    assert_eq!(full.bytes().await.unwrap(), plain);

    let part = http
        .get(&url)
        .header("range", "bytes=1000-1100")
        .send()
        .await
        .unwrap();
    assert_eq!(part.status(), 206);
    assert_eq!(part.headers()["content-range"], "bytes 1000-1100/5000");
    assert_eq!(part.bytes().await.unwrap(), plain[1000..=1100]);

    let suffix = http
        .get(&url)
        .header("range", "bytes=-10")
        .send()
        .await
        .unwrap();
    assert_eq!(suffix.bytes().await.unwrap(), plain[4990..]);
    let head = http.head(&url).send().await.unwrap();
    assert_eq!(head.headers()["content-length"], "5000");
    let unsatisfiable = http
        .get(&url)
        .header("range", "bytes=6000-")
        .send()
        .await
        .unwrap();
    assert_eq!(unsatisfiable.status(), 416);
    // If-Range with a different ETag → the whole file
    let if_range = http
        .get(&url)
        .header("range", "bytes=0-9")
        .header("if-range", "\"jiny\"")
        .send()
        .await
        .unwrap();
    assert_eq!(if_range.status(), 200);

    let unsigned = url.split('?').next().unwrap();
    assert_eq!(http.get(unsigned).send().await.unwrap().status(), 403);
    let tampered = url.replace("exp=", "exp=9");
    assert_eq!(http.get(&tampered).send().await.unwrap().status(), 403);

    // after the registration is canceled the source disappears
    drop(registration);
    assert_eq!(http.get(&url).send().await.unwrap().status(), 404);
}

/// Moving a folder between disks: change watching may have meanwhile created the copies at the target as other
/// versions; the path rewrite replaces them with the moved ones (previously a unique path → 1062).
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn moving_paths_replaces_files_found_during_copy(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = admin(&app).await;
    let (root_id, _) = add_root(&app, &admin).await;
    let root: Uuid = root_id.parse().unwrap();
    let item_id = Uuid::now_v7();
    sqlx::query("INSERT INTO media_items (id, kind, title, created_at, updated_at) VALUES (?, 'movie', 'Duna', NOW(6), NOW(6))")
        .bind(item_id)
        .execute(app.state.db())
        .await
        .unwrap();
    let mut tx = app.state.db().begin().await.unwrap();
    let mut add = async |path: &str| {
        let id = Uuid::now_v7();
        db_media::insert_file(
            &mut tx,
            &NewFile {
                added_at: None,
                id,
                media_item_id: item_id,
                source_kind: "local".into(),
                root_id: Some(root),
                rel_path: Some(path.into()),
                url: None,
                http_headers: None,
                delivery_mode: "proxy".into(),
                supports_range: true,
                source_config: None,
                etag: None,
                transform_id: None,
                transform_config: None,
                transform_rule_id: None,
                label: None,
                size: Some(1),
                plain_size: None,
                mtime: None,
                quick_hash: None,
                container: None,
                duration_ms: None,
                bitrate: None,
                probe: json!({}),
                mediainfo: None,
                summary: Default::default(),
                now: time::OffsetDateTime::now_utc(),
            },
        )
        .await
        .unwrap();
        id
    };
    let original = add("Old/Season 04/e1.mkv").await;
    let found = add("New/Season 04/e1.mkv").await;
    let other = add("New/Season 04/e2.mkv").await;
    tx.commit().await.unwrap();

    let mut conn = app.state.db().acquire().await.unwrap();
    let moved = roots::move_library_paths(&mut conn, root, "Old/Season 04", root, "New/Season 04")
        .await
        .unwrap();
    assert_eq!(moved, 1);
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, rel_path FROM media_files ORDER BY rel_path")
            .fetch_all(app.state.db())
            .await
            .unwrap();
    assert_eq!(
        rows,
        vec![
            (original, "New/Season 04/e1.mkv".to_owned()),
            (other, "New/Season 04/e2.mkv".to_owned())
        ]
    );
    assert!(!rows.iter().any(|(id, _)| *id == found));
}
