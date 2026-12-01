//! "Recently added": ordering titles by the latest added file (for a series, episodes).

use kinovna_db::items::{self, ListFilter};
use kinovna_db::media::{self as db_media, NewFile, Summary};
use serde_json::json;
use sqlx::MySqlPool;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

async fn item(
    pool: &MySqlPool,
    kind: &str,
    parent: Option<Uuid>,
    season: Option<i16>,
    episode: Option<i16>,
) -> Uuid {
    let id = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO media_items (id, kind, parent_id, title, season_number, episode_number, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, NOW(6), NOW(6))",
    )
    .bind(id)
    .bind(kind)
    .bind(parent)
    .bind(format!("{kind} {id}"))
    .bind(season)
    .bind(episode)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn file(pool: &MySqlPool, item_id: Uuid, added_at: OffsetDateTime) {
    let mut conn = pool.acquire().await.unwrap();
    db_media::insert_file(
        &mut conn,
        &NewFile {
            added_at: Some(added_at),
            id: Uuid::now_v7(),
            media_item_id: item_id,
            source_kind: "http".into(),
            root_id: None,
            rel_path: None,
            url: Some(format!("https://example.com/{item_id}.mkv")),
            http_headers: None,
            delivery_mode: "proxy".into(),
            supports_range: true,
            source_config: None,
            etag: None,
            transform_id: None,
            transform_config: None,
            transform_rule_id: None,
            label: None,
            size: None,
            plain_size: None,
            mtime: None,
            quick_hash: None,
            container: None,
            duration_ms: None,
            bitrate: None,
            probe: json!({}),
            mediainfo: None,
            summary: Summary::default(),
            now: OffsetDateTime::now_utc(),
        },
    )
    .await
    .unwrap();
}

async fn latest(pool: &MySqlPool, kind: &str) -> Vec<Uuid> {
    let filter = ListFilter {
        kind: Some(kind.into()),
        sort: Some("added".into()),
        limit: 10,
        ..Default::default()
    };
    items::list(pool, &filter)
        .await
        .unwrap()
        .into_iter()
        .map(|r| r.id)
        .collect()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn new_episode_moves_series_to_the_top(pool: MySqlPool) {
    let now = OffsetDateTime::now_utc();
    // an older series with one episode, a newer series added later
    let old = item(&pool, "series", None, None, None).await;
    let old_s1 = item(&pool, "season", Some(old), Some(1), None).await;
    let old_e1 = item(&pool, "episode", Some(old_s1), Some(1), Some(1)).await;
    file(&pool, old_e1, now - Duration::days(30)).await;
    let new = item(&pool, "series", None, None, None).await;
    let new_s1 = item(&pool, "season", Some(new), Some(1), None).await;
    let new_e1 = item(&pool, "episode", Some(new_s1), Some(1), Some(1)).await;
    file(&pool, new_e1, now - Duration::days(10)).await;
    assert_eq!(latest(&pool, "series").await, vec![new, old]);

    // a new episode is added to the older series: the series is first again
    let old_e2 = item(&pool, "episode", Some(old_s1), Some(1), Some(2)).await;
    file(&pool, old_e2, now - Duration::days(1)).await;
    assert_eq!(latest(&pool, "series").await, vec![old, new]);

    // a file with an old date (copied with a preserved time) keeps the order unchanged
    let old_s2 = item(&pool, "season", Some(new), Some(2), None).await;
    let new_e3 = item(&pool, "episode", Some(old_s2), Some(2), Some(1)).await;
    file(&pool, new_e3, now - Duration::days(20)).await;
    assert_eq!(latest(&pool, "series").await, vec![old, new]);

    // movies by their own file
    let movie_a = item(&pool, "movie", None, None, None).await;
    file(&pool, movie_a, now - Duration::days(5)).await;
    let movie_b = item(&pool, "movie", None, None, None).await;
    file(&pool, movie_b, now - Duration::days(50)).await;
    assert_eq!(latest(&pool, "movie").await, vec![movie_a, movie_b]);
}
