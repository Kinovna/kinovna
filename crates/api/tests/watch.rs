//! S8: playback progress, watched, resume and the next episode with track language,
//! the home screen and extension points (blocks, actions, scheduled tasks, job types).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use kinovna_extensions::jobs::{ConcurrencyGroup, JobContext, JobHandler, ProgressReporter};
use kinovna_extensions::tasks::{ScheduledTask, TaskOutcome};
use kinovna_extensions::types::{ItemRef, UserCtx};
use kinovna_extensions::ui::{
    ActionResult, BlockItem, HomeBlockProvider, ItemActionProvider, UiAction, UiBlock, UiBlockBody,
};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde_json::{Value, json};
use sqlx::MySqlPool;

struct Library {
    app: TestApp,
    admin: String,
    root: String,
    dir: std::path::PathBuf,
    media: Vec<u8>,
}

impl Library {
    async fn new(app: TestApp) -> Self {
        let admin = token(&app.setup_admin().await, "access_token");
        let dir = app.dir.path().join("media").join("Knihovna");
        std::fs::create_dir_all(&dir).unwrap();
        let sample = dir.join("sample.mkv");
        generate_mkv(&sample);
        let media = std::fs::read(&sample).unwrap();
        std::fs::remove_file(&sample).unwrap();
        let root = app
            .post(
                "/api/v1/admin/roots",
                Some(&admin),
                json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
            )
            .await
            .body["id"]
            .as_str()
            .unwrap()
            .to_owned();
        Self {
            app,
            admin,
            root,
            dir,
            media,
        }
    }

    async fn item(&self, body: Value) -> String {
        let res = self
            .app
            .post("/api/v1/admin/items", Some(&self.admin), body)
            .await;
        assert!(res.status.is_success(), "{}", res.raw);
        res.body["id"].as_str().unwrap().to_owned()
    }

    /// Adds a file to the item (a copy of the test MKV).
    async fn attach(&self, item: &str, name: &str) {
        std::fs::write(self.dir.join(name), &self.media).unwrap();
        let previews = self
            .app
            .post(
                &format!("/api/v1/admin/items/{item}/sources/analyze"),
                Some(&self.admin),
                json!({ "sources": [{ "type": "local", "root_id": self.root, "rel_path": name }] }),
            )
            .await;
        let res = self
            .app
            .post(
                &format!("/api/v1/admin/items/{item}/sources/commit"),
                Some(&self.admin),
                json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"], "target_item_id": item }] }),
            )
            .await;
        assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    }

    async fn progress(&self, item: &str, position_ms: i64, extra: Value) -> Value {
        let mut body = json!({ "media_item_id": item, "position_ms": position_ms, "duration_ms": 100_000, "event": "progress" });
        body.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let res = self
            .app
            .put("/api/v1/playback/progress", Some(&self.admin), body)
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
        res.body
    }

    async fn home(&self) -> Value {
        let res = self.app.get("/api/v1/home", Some(&self.admin)).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
        res.body
    }

    async fn detail(&self, id: &str) -> Value {
        self.app
            .get(&format!("/api/v1/items/{id}"), Some(&self.admin))
            .await
            .body
    }
}

fn block<'a>(home: &'a Value, id: &str) -> Option<&'a Value> {
    home["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == id)
}

fn block_items(home: &Value, id: &str) -> Vec<String> {
    block(home, id)
        .map(|b| {
            b["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["item_id"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn watch_state_continue_and_next_up(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let lib = Library::new(TestApp::new(pool).await).await;
    let movie = lib.item(json!({ "kind": "movie", "title": "Film" })).await;
    lib.attach(&movie, "film.mkv").await;
    let series = lib
        .item(json!({ "kind": "series", "title": "Seriál" }))
        .await;
    let season = lib
        .item(json!({ "kind": "season", "parent_id": series, "season_number": 1, "title": "1" }))
        .await;
    let mut episodes = Vec::new();
    for n in 1..=3 {
        let e = lib
            .item(json!({ "kind": "episode", "parent_id": season, "season_number": 1, "episode_number": n, "title": format!("Díl {n}") }))
            .await;
        lib.attach(&e, &format!("s01e0{n}.mkv")).await;
        episodes.push(e);
    }

    // newly added, nothing partly watched
    let home = lib.home().await;
    assert_eq!(home["version"], 1);
    assert!(block(&home, "core.continue").is_none());
    assert_eq!(
        block_items(&home, "core.latest_movies"),
        vec![movie.clone()]
    );
    assert_eq!(
        block_items(&home, "core.latest_series"),
        vec![series.clone()]
    );
    assert_eq!(home["items"][&series]["user_data"]["unwatched_count"], 3);
    assert_eq!(home["items"][&series]["user_data"]["started"], false);

    // a partly watched movie → continue
    let data = lib.progress(&movie, 30_000, json!({})).await;
    assert_eq!(data["position_ms"], 30_000);
    assert!((data["progress"].as_f64().unwrap() - 0.3).abs() < 0.01);
    let home = lib.home().await;
    assert_eq!(block_items(&home, "core.continue"), vec![movie.clone()]);
    assert_eq!(block(&home, "core.continue").unwrap()["style"], "landscape");

    // a fully watched movie → watched, from the start, disappears from continue
    let data = lib
        .progress(&movie, 95_000, json!({ "event": "stop" }))
        .await;
    assert_eq!(
        (
            data["watched"].as_bool(),
            data["position_ms"].as_i64(),
            data["watch_count"].as_i64()
        ),
        (Some(true), Some(0), Some(1))
    );
    assert!(block(&lib.home().await, "core.continue").is_none());
    assert_eq!(lib.detail(&movie).await["user_data"]["watched"], true);

    // episode 1 finished with Czech audio and subtitles → the next episode is episode 2 with the same tracks
    lib.progress(
        &episodes[0],
        99_000,
        json!({ "audio_language": "cze", "subtitle_language": "cze" }),
    )
    .await;
    let home = lib.home().await;
    assert_eq!(
        block_items(&home, "core.next_up"),
        vec![episodes[1].clone()]
    );
    assert_eq!(home["items"][&episodes[1]]["series_title"], "Seriál");
    assert_eq!(home["items"][&episodes[1]]["series_id"], series.as_str());
    // the episode detail knows which series it belongs to (a link), "Recently added" rows have "Show all"
    let detail = lib.detail(&episodes[1]).await;
    assert_eq!(detail["series_id"], series.as_str());
    assert_eq!(detail["series_title"], "Seriál");
    assert!(lib.detail(&movie).await["series_id"].is_null());
    if let Some(latest) = block(&home, "core.latest_series") {
        assert_eq!(latest["link"], "/library?kind=series&sort=added");
    }
    assert!(block(&home, "core.next_up").unwrap()["link"].is_null());
    assert_eq!(
        lib.detail(&episodes[0]).await["next_item_id"],
        episodes[1].as_str()
    );
    let plan = lib
        .app
        .post(
            "/api/v1/playback/plan",
            Some(&lib.admin),
            json!({ "media_item_id": episodes[1] }),
        )
        .await;
    assert_eq!(plan.status, StatusCode::OK, "{}", plan.raw);
    assert_eq!(plan.body["audio"]["language"], "cze");
    let selected: Vec<&Value> = plan.body["subtitles"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["selected"] == true)
        .collect();
    assert_eq!(selected.len(), 1, "{}", plan.raw);
    assert_eq!(selected[0]["language"], "cze");
    assert_eq!(plan.body["next_item_id"], episodes[2].as_str());

    // disabled subtitles are remembered for the whole series
    lib.progress(
        &episodes[1],
        10_000,
        json!({ "audio_language": "cze", "subtitle_language": null }),
    )
    .await;
    let plan = lib
        .app
        .post(
            "/api/v1/playback/plan",
            Some(&lib.admin),
            json!({ "media_item_id": episodes[2] }),
        )
        .await;
    assert!(
        plan.body["subtitles"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["selected"] == false)
    );

    // a partly watched episode 2 is in continue, not in next episode
    let home = lib.home().await;
    assert!(block_items(&home, "core.continue").contains(&episodes[1]));
    assert!(block(&home, "core.next_up").is_none());

    // bulk watched and back
    let res = lib
        .app
        .post(
            &format!("/api/v1/items/{series}/watched"),
            Some(&lib.admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(lib.detail(&series).await["user_data"]["unwatched_count"], 0);
    assert_eq!(lib.detail(&series).await["user_data"]["started"], true);
    let res = lib
        .app
        .call(
            Method::DELETE,
            &format!("/api/v1/items/{series}/watched"),
            Some(&lib.admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(lib.detail(&series).await["user_data"]["unwatched_count"], 3);
    // a canceled progress: nothing watched or partly watched
    assert_eq!(lib.detail(&series).await["user_data"]["started"], false);

    // another user has their own state
    let user = token(
        &lib.app.create_user(&lib.admin, "divak").await,
        "access_token",
    );
    let detail = lib
        .app
        .get(&format!("/api/v1/items/{movie}"), Some(&user))
        .await;
    // the state is always in the detail, empty for an unstarted item
    assert_eq!(detail.body["user_data"]["watched"], false, "{}", detail.raw);
    assert_eq!(detail.body["user_data"]["watch_count"], 0);
    assert!(detail.body["user_data"]["last_played_at"].is_null());

    let res = lib
        .app
        .put(
            "/api/v1/playback/progress",
            Some(&lib.admin),
            json!({ "media_item_id": series, "position_ms": 1, "event": "progress" }),
        )
        .await;
    assert_eq!(
        res.status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "only movies and episodes"
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn next_up_new_season_of_finished_series_goes_first(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let lib = Library::new(TestApp::new(pool).await).await;
    let episode = async |series: &str, season: i64, n: i64| {
        let s = lib
            .item(json!({ "kind": "season", "parent_id": series, "season_number": season, "title": season.to_string() }))
            .await;
        let e = lib
            .item(json!({ "kind": "episode", "parent_id": s, "season_number": season, "episode_number": n, "title": format!("Díl {n}") }))
            .await;
        lib.attach(&e, &format!("{series}-s{season}e{n}.mkv")).await;
        (s, e)
    };
    // a finished series A (watched earlier), a partly watched series B (watched later)
    let a = lib.item(json!({ "kind": "series", "title": "A" })).await;
    let (_, a1) = episode(&a, 1, 1).await;
    lib.progress(&a1, 99_000, json!({})).await;
    let b = lib.item(json!({ "kind": "series", "title": "B" })).await;
    let (b_season, b1) = episode(&b, 1, 1).await;
    let b2 = lib
        .item(json!({ "kind": "episode", "parent_id": b_season, "season_number": 1, "episode_number": 2, "title": "Díl 2" }))
        .await;
    lib.attach(&b2, "b-s1e2.mkv").await;
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    lib.progress(&b1, 99_000, json!({})).await;
    assert_eq!(
        block_items(&lib.home().await, "core.next_up"),
        vec![b2.clone()]
    );

    // A gets a new season: it goes before B, even though the user watched it earlier
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    let (_, a2) = episode(&a, 2, 1).await;
    assert_eq!(
        block_items(&lib.home().await, "core.next_up"),
        vec![a2.clone(), b2.clone()]
    );

    // in B a partly watched episode 3 (episode 2 skipped): B is in "Continue", not in "Next episode"
    let b3 = lib
        .item(json!({ "kind": "episode", "parent_id": b_season, "season_number": 1, "episode_number": 3, "title": "Díl 3" }))
        .await;
    lib.attach(&b3, "b-s1e3.mkv").await;
    lib.progress(&b3, 30_000, json!({})).await;
    let home = lib.home().await;
    assert_eq!(block_items(&home, "core.continue"), vec![b3]);
    assert_eq!(block_items(&home, "core.next_up"), vec![a2]);
}

// ---------- extension points ----------

struct Banner;

#[async_trait]
impl HomeBlockProvider for Banner {
    fn id(&self) -> &str {
        "plugin.test.banner"
    }
    fn order(&self) -> i32 {
        15
    }
    async fn blocks(&self, ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        Ok(vec![UiBlock {
            id: "plugin.test.notice".into(),
            body: UiBlockBody::Notice {
                title: None,
                text: format!(
                    "Hello in {}",
                    ctx.lang.as_ref().map(|l| l.as_str()).unwrap_or("?")
                ),
            },
        }])
    }
}

struct Broken;

#[async_trait]
impl HomeBlockProvider for Broken {
    fn id(&self) -> &str {
        "plugin.test.broken"
    }
    fn order(&self) -> i32 {
        5
    }
    async fn blocks(&self, _ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        Err(ExtError::Other("boom".into()))
    }
}

/// A block linking to an item that does not exist: the client does not get it in `items`.
struct Picks(String);

#[async_trait]
impl HomeBlockProvider for Picks {
    fn id(&self) -> &str {
        "plugin.test.picks"
    }
    fn order(&self) -> i32 {
        50
    }
    async fn blocks(&self, _ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        Ok(vec![UiBlock {
            id: "plugin.test.picks".into(),
            body: UiBlockBody::Row {
                title: "Picks".into(),
                style: kinovna_extensions::ui::RowStyle::Poster,
                items: vec![BlockItem {
                    item_id: uuid::Uuid::parse_str(&self.0).unwrap(),
                    progress: None,
                    badge: Some("92 %".into()),
                }],
                link: None,
            },
        }])
    }
}

/// New block types: a grid, a large card and a countdown (the title is filled in after creation).
struct Showcase(Arc<std::sync::Mutex<Option<uuid::Uuid>>>);

#[async_trait]
impl HomeBlockProvider for Showcase {
    fn id(&self) -> &str {
        "plugin.test.showcase"
    }
    fn order(&self) -> i32 {
        60
    }
    async fn blocks(&self, _ctx: &UserCtx) -> ExtResult<Vec<UiBlock>> {
        let Some(item) = *self.0.lock().unwrap() else {
            return Ok(Vec::new());
        };
        let at = time::OffsetDateTime::now_utc() + time::Duration::days(3);
        Ok(vec![
            UiBlock {
                id: "plugin.test.grid".into(),
                body: UiBlockBody::Grid {
                    title: "Mřížka".into(),
                    items: vec![BlockItem {
                        item_id: item,
                        progress: None,
                        badge: None,
                    }],
                },
            },
            UiBlock {
                id: "plugin.test.feature".into(),
                body: UiBlockBody::Feature {
                    item_id: item,
                    title: None,
                    text: Some("Doporučujeme".into()),
                    tags: vec!["Novinka".into()],
                },
            },
            UiBlock {
                id: "plugin.test.missing".into(),
                body: UiBlockBody::Feature {
                    item_id: uuid::Uuid::nil(),
                    title: None,
                    text: None,
                    tags: Vec::new(),
                },
            },
            UiBlock {
                id: "plugin.test.premiere".into(),
                body: UiBlockBody::Countdown {
                    title: "Premiéra".into(),
                    at,
                    text: None,
                    ended_text: None,
                    item_id: None,
                    image_url: None,
                },
            },
        ])
    }
}

struct Actions;

#[async_trait]
impl ItemActionProvider for Actions {
    fn id(&self) -> &str {
        "plugin.test.actions"
    }
    async fn actions(&self, _ctx: &UserCtx, item: &ItemRef) -> ExtResult<Vec<UiAction>> {
        Ok(vec![UiAction {
            id: "plugin.test.hello".into(),
            label: format!("Hello {}", item.title),
            icon: Some("sparkles".into()),
            input_schema: None,
        }])
    }
    async fn invoke(
        &self,
        _ctx: &UserCtx,
        action_id: &str,
        item: &ItemRef,
        input: Value,
    ) -> ExtResult<ActionResult> {
        Ok(ActionResult {
            message: Some(format!("{action_id} on {} with {input}", item.title)),
            refresh: true,
        })
    }
}

struct Task;

#[async_trait]
impl ScheduledTask for Task {
    fn id(&self) -> &str {
        "plugin.test.sync"
    }
    fn name(&self) -> &str {
        "Sync with service"
    }
    fn description(&self) -> &str {
        "Test task"
    }
    fn default_schedule(&self) -> &str {
        "0 0 5 * * *"
    }
    async fn run(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        progress.report(0.5);
        Ok(TaskOutcome {
            message: "synced 3".into(),
            result: json!({ "synced": 3 }),
        })
    }
}

struct Job(Arc<AtomicBool>);

#[async_trait]
impl JobHandler for Job {
    fn kind(&self) -> &str {
        "plugin.test.job"
    }
    fn group(&self) -> ConcurrencyGroup {
        ConcurrencyGroup::Maintenance
    }
    async fn run(&self, ctx: &JobContext<'_>, payload: Value) -> ExtResult<()> {
        ctx.progress.report(1.0);
        assert_eq!(payload["n"], 7);
        self.0.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn extensions_plug_into_home_actions_tasks_and_jobs(pool: MySqlPool) {
    let ran = Arc::new(AtomicBool::new(false));
    let job = Arc::new(Job(Arc::clone(&ran)));
    let app = TestApp::with_extensions(pool, |b| {
        b.home_blocks(Arc::new(Banner))
            .home_blocks(Arc::new(Broken))
            .home_blocks(Arc::new(Picks(uuid::Uuid::nil().to_string())))
            .item_actions(Arc::new(Actions))
            .task(Arc::new(Task))
            .job(job)
    })
    .await;
    let admin = token(&app.setup_admin().await, "access_token");

    // home screen: a broken extension does not matter, the plugin block is by order
    let home = app.get("/api/v1/home", Some(&admin)).await;
    assert_eq!(home.status, StatusCode::OK, "{}", home.raw);
    let ids: Vec<&str> = home.body["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["plugin.test.notice"], "{}", home.raw);
    assert_eq!(home.body["blocks"][0]["type"], "notice");
    assert_eq!(home.body["blocks"][0]["text"], "Hello in en");
    assert_eq!(
        home.body["items"],
        json!({}),
        "blocks with unknown items are dropped"
    );

    // an action on an item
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
    let actions = app
        .get(&format!("/api/v1/items/{item}/actions"), Some(&admin))
        .await;
    assert_eq!(
        actions.body[0]["provider"], "plugin.test.actions",
        "{}",
        actions.raw
    );
    assert_eq!(actions.body[0]["label"], "Hello Film");
    let res = app
        .post(
            &format!("/api/v1/items/{item}/actions/plugin.test.hello"),
            Some(&admin),
            json!({ "x": 1 }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(
        res.body["message"],
        "plugin.test.hello on Film with {\"x\":1}"
    );
    assert_eq!(res.body["refresh"], true);
    let res = app
        .post(
            &format!("/api/v1/items/{item}/actions/nope"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // an extension's scheduled task has a schedule in settings and runs like built-in ones
    let tasks = app.get("/api/v1/admin/tasks", Some(&admin)).await.body;
    let task = tasks
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "plugin.test.sync")
        .unwrap()
        .clone();
    assert_eq!(task["name"], "Sync with service");
    assert_eq!(task["category"], "plugins");
    assert_eq!(task["schedule"], "0 0 5 * * *");
    let res = app
        .post(
            "/api/v1/admin/tasks/plugin.test.sync/run",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    let mut last = Value::Null;
    for _ in 0..50 {
        let list = app.get("/api/v1/admin/tasks", Some(&admin)).await.body;
        let t = list
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["id"] == "plugin.test.sync")
            .unwrap()
            .clone();
        if t["running"].is_null() && !t["last_run"].is_null() {
            last = t["last_run"].clone();
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(last["status"], "completed", "{last}");
    assert_eq!(last["result"]["synced"], 3);
    let res = app
        .put(
            "/api/v1/admin/tasks/plugin.test.sync/schedule",
            Some(&admin),
            json!({ "schedule": "" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // a job type from an extension is handled by the queue
    let id = kinovna_db::jobs::enqueue(
        app.state.db(),
        "plugin.test.job",
        &json!({ "n": 7 }),
        time::OffsetDateTime::now_utc(),
    )
    .await
    .unwrap();
    assert!(
        kinovna_api::services::jobs::process_next(&app.state)
            .await
            .unwrap()
    );
    assert!(ran.load(Ordering::SeqCst));
    let job = kinovna_db::jobs::get(app.state.db(), id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(job.status, "done");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn grid_feature_and_countdown_blocks(pool: MySqlPool) {
    let item_slot = Arc::new(std::sync::Mutex::new(None));
    let slot = Arc::clone(&item_slot);
    let app =
        TestApp::with_extensions(pool, move |b| b.home_blocks(Arc::new(Showcase(slot)))).await;
    let admin = token(&app.setup_admin().await, "access_token");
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
    *item_slot.lock().unwrap() = Some(uuid::Uuid::parse_str(&item).unwrap());

    let home = app.get("/api/v1/home", Some(&admin)).await;
    let blocks: Vec<(&str, &str)> = home.body["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["id"].as_str().unwrap().starts_with("plugin.test."))
        .map(|b| (b["id"].as_str().unwrap(), b["type"].as_str().unwrap()))
        .collect();
    assert_eq!(
        blocks,
        [
            ("plugin.test.grid", "grid"),
            ("plugin.test.feature", "feature"),
            ("plugin.test.premiere", "countdown")
        ],
        "a feature of an unknown title is dropped: {}",
        home.raw
    );
    assert_eq!(home.body["items"][&item]["title"], "Film");
    let feature = home.body["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"] == "plugin.test.feature")
        .unwrap();
    assert_eq!(feature["tags"], json!(["Novinka"]));
}
