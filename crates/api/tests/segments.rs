//! Library files for plugins: a list with the title (file organization) and segments in media
//! (files to analyze, saving segments and verifying times).

mod common;

use common::TestApp;
use kinovna_api::services::library_host::HostLibrary;
use kinovna_db::media::{self as db_media, NewFile, Summary};
use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::segments::{MediaSegment, SegmentKind};
use serde_json::json;
use sqlx::MySqlPool;
use uuid::Uuid;

async fn local_file(pool: &MySqlPool, root: Uuid, duration_ms: i64) -> Uuid {
    let item = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_items (id, kind, title, created_at, updated_at) VALUES (?, 'movie', 'Duna', NOW(6), NOW(6))",
    )
    .bind(item)
    .execute(pool)
    .await
    .unwrap();
    attach(pool, root, item, duration_ms).await
}

/// File of the item `item` in the storage `root`.
async fn attach(pool: &MySqlPool, root: Uuid, item: Uuid, duration_ms: i64) -> Uuid {
    let id = Uuid::now_v7();
    let mut conn = pool.acquire().await.unwrap();
    db_media::insert_file(
        &mut conn,
        &NewFile {
            added_at: None,
            id,
            media_item_id: item,
            source_kind: "local".into(),
            root_id: Some(root),
            rel_path: Some(format!("Movies/Duna {id}.mkv")),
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
            container: Some("mkv".into()),
            duration_ms: Some(duration_ms),
            bitrate: None,
            probe: json!({}),
            mediainfo: None,
            summary: Summary::default(),
            now: time::OffsetDateTime::now_utc(),
        },
    )
    .await
    .unwrap();
    id
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn plugin_segments_for_local_files(pool: MySqlPool) {
    let app = TestApp::new(pool.clone()).await;
    let root = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO storage_roots (id, name, mount_path, writable, scan_enabled, watch_enabled, created_at, updated_at)
         VALUES (?, 'Media', '/media', FALSE, FALSE, FALSE, NOW(6), NOW(6))",
    )
    .bind(root)
    .execute(&pool)
    .await
    .unwrap();
    let file = local_file(&pool, root, 3_000_000).await;
    let library = HostLibrary(app.state.clone());

    let todo = library.segment_files("introskip", None, 10).await.unwrap();
    assert_eq!(todo.len(), 1);
    assert_eq!(todo[0].file_id, file);
    assert!(
        todo[0].path.ends_with(&format!("Duna {file}.mkv")),
        "{}",
        todo[0].path
    );
    assert_eq!(todo[0].duration_ms, Some(3_000_000));

    // list of library files for organization (path relative to the root, filter by root)
    let files = library.library_files(Some(root), None, 10).await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].root_id, root);
    assert_eq!(files[0].rel_path, format!("Movies/Duna {file}.mkv"));
    assert_eq!(files[0].info.item.title, "Duna");
    let other_root = Uuid::now_v7();
    assert!(
        library
            .library_files(Some(other_root), None, 10)
            .await
            .unwrap()
            .is_empty()
    );

    // an invalid segment is rejected
    let bad = vec![MediaSegment {
        kind: SegmentKind::Intro,
        start_ms: 50_000,
        end_ms: 40_000,
    }];
    assert!(library.set_segments("introskip", file, bad).await.is_err());

    let segments = vec![
        MediaSegment {
            kind: SegmentKind::Intro,
            start_ms: 30_000,
            end_ms: 90_000,
        },
        // subtitles to the end: an end past the end of the file is shortened
        MediaSegment {
            kind: SegmentKind::Credits,
            start_ms: 2_900_000,
            end_ms: 9_999_999,
        },
    ];
    library
        .set_segments("introskip", file, segments)
        .await
        .unwrap();
    let stored = kinovna_db::segments::of_file(&pool, file).await.unwrap();
    let times: Vec<(&str, i64, i64)> = stored
        .iter()
        .map(|s| (s.kind.as_str(), s.start_ms, s.end_ms))
        .collect();
    assert_eq!(
        times,
        [("intro", 30_000, 90_000), ("credits", 2_900_000, 3_000_000)]
    );

    // a processed file is not offered to the plugin again, to another plugin it is
    assert!(
        library
            .segment_files("introskip", None, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        library
            .segment_files("other", None, 10)
            .await
            .unwrap()
            .len(),
        1
    );

    // new segments of the same plugin replace the old ones, an empty list = no segments
    library
        .set_segments("introskip", file, Vec::new())
        .await
        .unwrap();
    assert!(
        kinovna_db::segments::of_file(&pool, file)
            .await
            .unwrap()
            .is_empty()
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn library_index_skips_episodes_without_a_file(pool: MySqlPool) {
    let app = TestApp::new(pool.clone()).await;
    let root = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO storage_roots (id, name, mount_path, writable, scan_enabled, watch_enabled, created_at, updated_at)
         VALUES (?, 'Media', '/media', FALSE, FALSE, FALSE, NOW(6), NOW(6))",
    )
    .bind(root)
    .execute(&pool)
    .await
    .unwrap();
    let item = async |kind: &str, parent: Option<Uuid>, season: i16, episode: Option<i16>| {
        let id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO media_items (id, kind, parent_id, title, season_number, episode_number, created_at, updated_at)
             VALUES (?, ?, ?, 'Ústav', ?, ?, NOW(6), NOW(6))",
        )
        .bind(id)
        .bind(kind)
        .bind(parent)
        .bind(season)
        .bind(episode)
        .execute(&pool)
        .await
        .unwrap();
        id
    };
    let series = item("series", None, 0, None).await;
    let s1 = item("season", Some(series), 1, None).await;
    let s2 = item("season", Some(series), 2, None).await;
    let downloaded = item("episode", Some(s1), 1, Some(1)).await;
    // an episode only from metadata (a new season, not downloaded yet)
    let announced = item("episode", Some(s2), 2, Some(1)).await;
    attach(&pool, root, downloaded, 3_000_000).await;

    let index = HostLibrary(app.state.clone()).index().await.unwrap();
    let ids: Vec<Uuid> = index.iter().map(|i| i.id).collect();
    assert!(ids.contains(&series));
    assert!(ids.contains(&downloaded));
    assert!(!ids.contains(&announced));
    let episode = index.iter().find(|i| i.id == downloaded).unwrap();
    assert_eq!(
        (episode.series_id, episode.season, episode.episode),
        (Some(series), Some(1), Some(1))
    );
}
