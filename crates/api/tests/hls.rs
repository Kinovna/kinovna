//! S6 integration tests: HLS sessions (remux and audio transcode via ffmpeg), seek and cleanup.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use kinovna_api::services::hls::{HlsSessions, NewSession};
use kinovna_extensions::source::FfmpegInput;
use kinovna_media::hls::{self, HlsAudio, HlsJob, StreamInfo};
use serde_json::json;
use sqlx::MySqlPool;
use uuid::Uuid;

fn new_session(input: &std::path::Path, audio: HlsAudio, device_id: Uuid) -> NewSession {
    NewSession {
        user_id: Uuid::nil(),
        device_id,
        file_id: Uuid::nil(),
        job: HlsJob {
            input: FfmpegInput {
                input: input.to_string_lossy().into_owned(),
                pre_input_args: Vec::new(),
                is_network: false,
            },
            audio,
            video_codec: Some("h264".into()),
            dolby_vision: false,
            start_ms: 0,
            segment_seconds: 1,
        },
        info: StreamInfo::default(),
        registration: None,
    }
}

#[tokio::test]
async fn session_lifecycle_without_database() {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let media = dir.path().join("film.mkv");
    generate_mkv(&media);
    let sessions = HlsSessions::new(dir.path());

    // EAC3 5.1 → AAC stereo
    let audio = HlsAudio::Encode {
        stream: 1,
        codec: "aac".into(),
        bitrate_kbps: 192,
        channels: 2,
    };
    let session = sessions
        .create(new_session(&media, audio, Uuid::from_u128(1)), 2)
        .await
        .unwrap();
    let playlist = session.playlist("ffmpeg").await.unwrap();
    assert!(
        playlist.contains("#EXT-X-MAP:URI=\"init.mp4\""),
        "{playlist}"
    );
    assert!(hls::segment_count(&playlist) >= 1);
    let init = session.media_file("init.mp4").await.unwrap();
    assert!(std::fs::metadata(&init).unwrap().len() > 0);
    assert!(session.media_file("../secrets.json").await.is_err());

    // seek restarts ffmpeg from a new position
    session.restart(500, "ffmpeg").await.unwrap();
    assert_eq!(session.start_ms().await, 500);
    assert!(session.playlist("ffmpeg").await.is_ok());

    // session limit, the second device does not fit
    let other = sessions
        .create(
            new_session(&media, HlsAudio::Copy { stream: 1 }, Uuid::from_u128(2)),
            2,
        )
        .await;
    assert!(other.is_ok());
    let third = sessions
        .create(new_session(&media, HlsAudio::None, Uuid::from_u128(3)), 2)
        .await;
    assert!(third.is_err(), "max_sessions");
    // the same device replaces the old session
    let replaced = sessions
        .create(new_session(&media, HlsAudio::None, Uuid::from_u128(2)), 2)
        .await
        .unwrap();
    assert_eq!(sessions.count(), 2);
    assert!(sessions.get(other.unwrap().id).is_none());

    // idle sessions are cleaned up by the reaper including files
    let session_dir = session.dir().to_owned();
    tokio::time::sleep(Duration::from_millis(50)).await;
    sessions.reap(Duration::from_millis(10)).await;
    assert_eq!(sessions.count(), 0);
    assert!(!session_dir.exists());
    assert!(sessions.get(replaced.id).is_none());
}

/// A movie with a file in a new root (generated MKV). Returns the item ID.
async fn film(app: &TestApp, admin: &str) -> String {
    let dir = app.dir.path().join("media").join("Knihovna");
    std::fs::create_dir_all(&dir).unwrap();
    generate_mkv(&dir.join("Film.2020.mkv"));
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(admin),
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
            Some(admin),
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": "Film.2020.mkv" }] }),
        )
        .await;
    let res = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/commit"),
            Some(admin),
            json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"] }] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    item
}

/// The signed-in user's device can only do HLS and AAC stereo → the movie's audio must be converted.
async fn hls_aac_device(app: &TestApp, token: &str) {
    let device = app.get("/api/v1/me", Some(token)).await.body["device_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let caps = format!("/api/v1/devices/{device}/capabilities");
    let mut profile = app.get(&caps, Some(token)).await.body["profile"].clone();
    profile["delivery"] = json!({ "direct": false, "hls": true });
    profile["audio"] = json!([{ "codec": "aac", "max_channels": 2 }]);
    assert_eq!(
        app.put(&caps, Some(token), profile).await.status,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn hls_plan_playlist_segments_seek_and_end(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let item = film(&app, &admin).await;
    hls_aac_device(&app, &admin).await;

    let plan = app
        .post(
            "/api/v1/playback/plan",
            Some(&admin),
            json!({ "media_item_id": item, "start_ms": 200 }),
        )
        .await;
    assert_eq!(plan.status, StatusCode::OK, "{}", plan.raw);
    let plan = plan.body;
    assert_eq!(plan["method"], "audio_transcode", "{plan}");
    assert_eq!(plan["stream_offset_ms"], 200);
    let session = plan["session_id"].as_str().unwrap().to_owned();
    let master_url = plan["url"].as_str().unwrap().to_owned();
    assert!(master_url.starts_with(&format!("/api/v1/hls/{session}/master.m3u8?uid=")));

    let (status, _, body) = app.raw(Method::GET, &master_url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let master = String::from_utf8(body).unwrap();
    assert!(master.contains("CODECS=\"avc1."), "{master}");
    assert!(master.contains("mp4a.40.2"));
    let index_url = master.lines().last().unwrap();
    let base = format!("/api/v1/hls/{session}/");

    let (status, headers, body) = app
        .raw(Method::GET, &format!("{base}{index_url}"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/vnd.apple.mpegurl");
    let index = String::from_utf8(body).unwrap();
    let segment = index.lines().find(|l| l.starts_with("seg_")).unwrap();
    assert!(
        segment.contains("?uid="),
        "segment URIs carry the signature"
    );
    let (status, _, body) = app.raw(Method::GET, &format!("{base}{segment}"), &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!body.is_empty());

    // nothing without a signature
    let (status, _, _) = app
        .raw(Method::GET, &format!("{base}{}", hls::INDEX), &[])
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // seek with a Bearer token
    let res = app
        .post(
            &format!("/api/v1/hls/{session}/seek"),
            Some(&admin),
            json!({ "position_ms": 700 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["stream_offset_ms"], 700);
    let (status, _, _) = app
        .raw(Method::GET, &format!("{base}{index_url}"), &[])
        .await;
    assert_eq!(status, StatusCode::OK);

    // another user does not see the session
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/hls/{session}"),
            Some(&user),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    let session_dir = app.dir.path().join("hls").join(&session);
    assert!(session_dir.exists());
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/hls/{session}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert!(!session_dir.exists(), "session files are deleted");
    let (status, _, _) = app.raw(Method::GET, &master_url, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn audio_transcode_needs_permission(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let item = film(&app, &admin).await;
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    hls_aac_device(&app, &user).await;
    let plan = |token: String| {
        let app = &app;
        let item = item.clone();
        async move {
            app.post(
                "/api/v1/playback/plan",
                Some(&token),
                json!({ "media_item_id": item }),
            )
            .await
            .body
        }
    };
    // the default role may convert
    let allowed = plan(user.clone()).await;
    assert_eq!(allowed["method"], "audio_transcode", "{allowed}");
    // without permission: unplayable with a reason, no stream
    let res = app
        .call(
            Method::PATCH,
            "/api/v1/admin/roles/user",
            Some(&admin),
            Some(json!({ "permissions": ["playback.download"] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let denied = plan(user).await;
    assert_eq!(denied["method"], "unsupported", "{denied}");
    assert!(denied["url"].is_null(), "{denied}");
    assert!(
        denied["reasons"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r == "transcode_not_allowed"),
        "{denied}"
    );
}
