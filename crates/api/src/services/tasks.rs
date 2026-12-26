//! Scheduled tasks (the "Scheduled tasks" page, like in Jellyfin): library scanning,
//! metadata refresh, file checks and cleanup. Each has a schedule in settings (group `tasks`),
//! can be started manually, reports progress and stores a run history. Tasks from extensions
//! (`ScheduledTask` in the registry) are shown and scheduled the same way as built-in ones.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kinovna_db::{files as db_files, jobs as db_jobs, roots, tasks as db_tasks};
use kinovna_domain::settings::keys;
use kinovna_extensions::ExtError;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::source::SourceStatus;
use kinovna_extensions::tasks::{ScheduledTask, TaskOutcome, schedule_key};
use serde::Serialize;
use serde_json::json;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::{external, jobs, moves, scan, schedule, sources};
use crate::state::AppState;

pub const SCAN_LIBRARIES: &str = "scan_libraries";
pub const REFRESH_METADATA: &str = "refresh_metadata";
pub const CHECK_MEDIA: &str = "check_media";
pub const CLEANUP: &str = "cleanup";
pub const UPDATE_PLUGINS: &str = "update_plugins";
pub const IDENTIFY_FOUND: &str = "identify_found";

/// After how many consecutive failed checks an HTTP source is `unreachable` (specification 5.17).
const UNREACHABLE_AFTER: i32 = 3;
const FAILED_JOBS_DAYS: i64 = 90;
const HISTORY_DAYS: i64 = 90;

pub struct TaskDef {
    pub id: &'static str,
    /// `library`, `maintenance`
    pub category: &'static str,
    /// Settings key with the cron expression.
    pub schedule_key: &'static str,
}

pub const TASKS: &[TaskDef] = &[
    TaskDef {
        id: SCAN_LIBRARIES,
        category: "library",
        schedule_key: keys::JOBS_SCAN_CRON,
    },
    TaskDef {
        id: IDENTIFY_FOUND,
        category: "library",
        schedule_key: keys::JOBS_IDENTIFY_CRON,
    },
    TaskDef {
        id: REFRESH_METADATA,
        category: "library",
        schedule_key: keys::JOBS_METADATA_REFRESH_CRON,
    },
    TaskDef {
        id: CHECK_MEDIA,
        category: "maintenance",
        schedule_key: keys::JOBS_HEALTH_CRON,
    },
    TaskDef {
        id: CLEANUP,
        category: "maintenance",
        schedule_key: keys::JOBS_CLEANUP_CRON,
    },
    TaskDef {
        id: UPDATE_PLUGINS,
        category: "maintenance",
        schedule_key: keys::JOBS_PLUGIN_UPDATE_CRON,
    },
];

/// Who executes the task.
#[derive(Clone)]
pub enum Runner {
    Core(&'static str),
    Extension(Arc<dyn ScheduledTask>),
}

/// Built-in or extension task in a uniform shape.
#[derive(Clone)]
pub struct TaskInfo {
    pub id: String,
    pub category: String,
    pub schedule_key: String,
    /// Name and description from the extension (built-in tasks are translated by the UI by ID).
    pub name: Option<String>,
    pub description: Option<String>,
    pub runner: Runner,
}

/// All tasks: built-in, then from extensions.
pub fn all(state: &AppState) -> Vec<TaskInfo> {
    let core = TASKS.iter().map(|d| TaskInfo {
        id: d.id.to_owned(),
        category: d.category.to_owned(),
        schedule_key: d.schedule_key.to_owned(),
        name: None,
        description: None,
        runner: Runner::Core(d.id),
    });
    let extensions = state
        .extensions()
        .scheduled_tasks()
        .into_iter()
        .map(|t| TaskInfo {
            id: t.id().to_owned(),
            category: t.category().to_owned(),
            schedule_key: schedule_key(t.id()),
            name: Some(t.name().to_owned()),
            description: Some(t.description().to_owned()),
            runner: Runner::Extension(Arc::clone(&t)),
        });
    core.chain(extensions).collect()
}

pub fn find(state: &AppState, id: &str) -> Option<TaskInfo> {
    all(state).into_iter().find(|t| t.id == id)
}

/// Running task (in memory).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LiveRun {
    pub run_id: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub started_at: OffsetDateTime,
    /// 0–1, `null` = unknown
    pub progress: Option<f64>,
}

#[derive(Default)]
pub struct Tasks(Mutex<HashMap<String, LiveRun>>);

impl Tasks {
    pub fn running(&self, id: &str) -> Option<LiveRun> {
        self.0.lock().expect("tasks lock").get(id).cloned()
    }

    fn begin(&self, id: &str) -> Option<LiveRun> {
        let mut map = self.0.lock().expect("tasks lock");
        if map.contains_key(id) {
            return None;
        }
        let run = LiveRun {
            run_id: Uuid::now_v7(),
            started_at: OffsetDateTime::now_utc(),
            progress: Some(0.0),
        };
        map.insert(id.to_owned(), run.clone());
        Some(run)
    }

    fn progress(&self, id: &str, value: f64) {
        if let Some(run) = self.0.lock().expect("tasks lock").get_mut(id) {
            run.progress = Some(value.clamp(0.0, 1.0));
        }
    }

    fn end(&self, id: &str) {
        self.0.lock().expect("tasks lock").remove(id);
    }
}

/// Progress reporting from a running task (also for extensions via `ProgressReporter`).
struct Progress<'a> {
    state: &'a AppState,
    id: &'a str,
}

impl Progress<'_> {
    fn set(&self, done: usize, total: usize) {
        let value = if total == 0 {
            1.0
        } else {
            done as f64 / total as f64
        };
        self.report(value);
    }
}

impl ProgressReporter for Progress<'_> {
    fn report(&self, progress: f64) {
        self.state.tasks().progress(self.id, progress);
    }
}

/// Next scheduled run by the cron expression in the server's local time (`None` = manual only).
pub fn next_run(expr: &str) -> Option<OffsetDateTime> {
    let expr = expr.trim();
    if expr.is_empty() {
        return None;
    }
    let next = cron::Schedule::from_str(expr)
        .ok()?
        .upcoming(chrono::Local)
        .next()?;
    OffsetDateTime::from_unix_timestamp(next.timestamp()).ok()
}

/// Starts a task in the background. A running task returns `409`.
pub fn start(state: &AppState, id: &str, trigger: &'static str) -> AppResult<LiveRun> {
    let task = find(state, id).ok_or(AppError::NotFound)?;
    let live = state
        .tasks()
        .begin(&task.id)
        .ok_or_else(|| AppError::Conflict("the task is already running".into()))?;
    let state = state.clone();
    let run = live.clone();
    tokio::spawn(async move { execute(&state, &task, run, trigger).await });
    Ok(live)
}

async fn execute(state: &AppState, task: &TaskInfo, run: LiveRun, trigger: &str) {
    let id = task.id.as_str();
    if let Err(err) = db_tasks::start(state.db(), run.run_id, id, trigger, run.started_at).await {
        tracing::warn!(task = id, error = %err, "cannot store task start");
    }
    state.events().publish(
        None,
        EventPayload::TaskStarted {
            task_id: id.to_owned(),
        },
    );
    let progress = Progress { state, id };
    // a plugin process crash or an unavailable service: the task is retried
    let mut retryable = false;
    let result = match &task.runner {
        Runner::Core(SCAN_LIBRARIES) => scan_libraries(state, &progress).await,
        Runner::Core(IDENTIFY_FOUND) => identify_found(state, &progress).await,
        Runner::Core(REFRESH_METADATA) => refresh_metadata(state, &progress).await,
        Runner::Core(CHECK_MEDIA) => check_media(state, &progress).await,
        Runner::Core(CLEANUP) => cleanup(state).await,
        Runner::Core(UPDATE_PLUGINS) => update_plugins(state, &progress).await,
        Runner::Core(_) => Err(AppError::NotFound),
        // an extension error is only recorded, the server keeps running
        Runner::Extension(t) => t.run(&progress).await.map_err(|e| {
            retryable = matches!(e, ExtError::Unavailable(_));
            AppError::Unavailable(e.to_string())
        }),
    };
    let (status, message, counts) = match result {
        Ok(o) => ("completed", o.message, Some(o.result)),
        Err(e) => ("failed", e.to_string(), None),
    };
    tracing::info!(task = id, status, message, "task finished");
    if let Err(err) = db_tasks::finish(
        state.db(),
        run.run_id,
        status,
        &message,
        counts.as_ref(),
        OffsetDateTime::now_utc(),
    )
    .await
    {
        tracing::warn!(task = id, error = %err, "cannot store task result");
    }
    state.tasks().end(id);
    state.events().publish(
        None,
        EventPayload::TaskFinished {
            task_id: id.to_owned(),
            success: status == "completed",
        },
    );
    schedule_retry(state, id, status == "completed", retryable);
}

/// Pauses before retrying a task after an error (then it waits for the next scheduled run).
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_secs(60),
    Duration::from_secs(5 * 60),
    Duration::from_secs(15 * 60),
];

/// How many times in a row the task was retried (success resets the counter).
static RETRIES: std::sync::LazyLock<Mutex<HashMap<String, usize>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// A plugin task that ended with a process crash or an unavailable service is retried
/// after 1, 5 and 15 minutes; then only at the next scheduled time.
fn schedule_retry(state: &AppState, id: &str, success: bool, retryable: bool) {
    let mut retries = RETRIES.lock().expect("task retries lock");
    if success || !retryable {
        retries.remove(id);
        return;
    }
    let attempt = retries.entry(id.to_owned()).or_insert(0);
    let Some(delay) = RETRY_DELAYS.get(*attempt).copied() else {
        retries.remove(id);
        tracing::warn!(
            task = id,
            "task keeps failing, next attempt at the scheduled time"
        );
        return;
    };
    *attempt += 1;
    tracing::info!(
        task = id,
        attempt = *attempt,
        delay_s = delay.as_secs(),
        "task failed, retrying later"
    );
    let state = state.clone();
    let id = id.to_owned();
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        if let Err(err) = start(&state, &id, "retry") {
            tracing::debug!(task = id, error = %err, "task retry skipped");
        }
    });
}

/// Schedulers of all tasks; interrupted runs from before are marked as failed.
pub fn spawn_schedulers(state: AppState) {
    let startup = state.clone();
    tokio::spawn(async move {
        if let Err(err) = db_tasks::fail_interrupted(startup.db(), OffsetDateTime::now_utc()).await
        {
            tracing::warn!(error = %err, "cannot close interrupted task runs");
        }
    });
    // one loop over the current task list: plugin tasks come and go at runtime
    tokio::spawn(async move {
        let mut plans: HashMap<String, (String, Option<chrono::DateTime<chrono::Local>>)> =
            HashMap::new();
        let mut tick = tokio::time::interval(schedule::CHECK_INTERVAL);
        loop {
            tick.tick().await;
            let snapshot = state.settings().snapshot();
            let now = chrono::Local::now();
            let tasks = all(&state);
            plans.retain(|id, _| tasks.iter().any(|t| &t.id == id));
            for task in tasks {
                let expr = snapshot.str(&task.schedule_key);
                let plan = plans
                    .entry(task.id.clone())
                    .or_insert_with(|| (String::new(), None));
                if plan.0 != expr {
                    *plan = (
                        expr.clone(),
                        schedule::next_run(&task.schedule_key, &expr, now),
                    );
                }
                if plan.1.is_some_and(|at| at <= now) {
                    plan.1 = schedule::next_run(&task.schedule_key, &expr, now);
                    tracing::info!(task = task.id, "scheduled task started");
                    if let Err(err) = start(&state, &task.id, "schedule") {
                        tracing::debug!(task = task.id, error = %err, "scheduled run skipped");
                    }
                }
            }
        }
    });
}

// ---------- tasks ----------

/// Task result: an English message for the log and history, and counts for the translated text in the UI
/// (`key` optionally replaces the default text key `tasks.result.<task>`).
type Outcome = TaskOutcome;

async fn scan_libraries(state: &AppState, progress: &Progress<'_>) -> AppResult<Outcome> {
    let list: Vec<_> = roots::list(state.db())
        .await?
        .into_iter()
        .filter(|r| r.active && r.scan_enabled)
        .collect();
    if list.is_empty() {
        return Ok(Outcome {
            message: "no storage folder has scanning enabled".into(),
            result: json!({ "key": "no_folders" }),
        });
    }
    let (mut added, mut failed) = (0u32, 0usize);
    for (i, root) in list.iter().enumerate() {
        match scan::scan_and_wait(state, root.clone()).await {
            Ok(status) => added += status.added,
            Err(err) => {
                failed += 1;
                tracing::warn!(root = %root.id, error = %err, "scan failed");
            }
        }
        progress.set(i + 1, list.len());
    }
    if failed == list.len() {
        return Err(AppError::Unavailable("all scans failed".into()));
    }
    Ok(Outcome {
        message: format!(
            "{} folders scanned, {added} new files, {failed} failed",
            list.len()
        ),
        result: json!({ "folders": list.len(), "added": added, "failed": failed }),
    })
}

async fn identify_found(state: &AppState, progress: &Progress<'_>) -> AppResult<Outcome> {
    let c = scan::reidentify(state, |done, total| progress.set(done, total)).await?;
    Ok(Outcome {
        message: format!(
            "{} files added, {} new suggestions, {} still waiting",
            c.imported, c.suggested, c.remaining
        ),
        result: json!({ "imported": c.imported, "suggested": c.suggested, "remaining": c.remaining }),
    })
}

async fn refresh_metadata(state: &AppState, progress: &Progress<'_>) -> AppResult<Outcome> {
    let days = state
        .settings()
        .snapshot()
        .int(keys::METADATA_REFRESH_DAYS)
        .max(1);
    let ids = kinovna_db::items::due_for_refresh(state.db(), days).await?;
    let mut queued = Vec::new();
    for item_id in ids {
        if let Some(job) = jobs::enqueue_refresh(state, item_id).await? {
            queued.push(job);
        }
    }
    // progress = completed tasks from the batch
    let total = queued.len();
    loop {
        let statuses = db_jobs::statuses(state.db(), &queued).await?;
        let pending = statuses
            .iter()
            .filter(|(_, s)| s == "queued" || s == "running")
            .count();
        progress.set(total - pending, total);
        if pending == 0 {
            let failed = statuses.iter().filter(|(_, s)| s == "failed").count();
            return Ok(Outcome {
                message: format!("{total} titles refreshed, {failed} failed"),
                result: json!({ "titles": total, "failed": failed }),
            });
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn check_media(state: &AppState, progress: &Progress<'_>) -> AppResult<Outcome> {
    let ids = db_files::all_ids(state.db()).await?;
    let (mut missing, mut unreachable, mut changed) = (0, 0, 0);
    let mut synced = external::Synced::default();
    for (i, id) in ids.iter().enumerate() {
        progress.set(i, ids.len());
        let Some(file) = db_files::file(state.db(), *id).await? else {
            continue;
        };
        let now = OffsetDateTime::now_utc();
        let health = match sources::resolve_file(state, &file).await {
            Ok(source) => source.provider.health(&source.stored).await.ok(),
            Err(_) => None,
        };
        let (status, failed) = match health {
            Some(h) if h.status == SourceStatus::Ok => {
                // a different size (an overwritten or completed file): analyze again, otherwise
                // the old size, tracks and summary stay (4K, HDR…)
                if h.changed {
                    changed += 1;
                    match crate::routes::admin_sources::reanalyze_file(state, &file).await {
                        Ok(()) => state.events().publish(
                            None,
                            EventPayload::ItemUpdated {
                                item_id: file.media_item_id,
                            },
                        ),
                        Err(err) => {
                            tracing::warn!(file = %id, error = %err, "reanalysis of a changed file failed")
                        }
                    }
                }
                ("ok", 0)
            }
            Some(h) if h.status == SourceStatus::Missing => {
                missing += 1;
                ("missing", file_failures(state, *id).await? + 1)
            }
            _ => {
                // network error: unavailable only after several failed checks in a row
                let failed = file_failures(state, *id).await? + 1;
                let status = if failed >= UNREACHABLE_AFTER {
                    unreachable += 1;
                    "unreachable"
                } else {
                    file.status.as_str()
                };
                (status, failed)
            }
        };
        db_files::set_check_result(state.db(), *id, status, failed, now).await?;
        if status != file.status {
            state.events().publish(
                None,
                EventPayload::FileStatusChanged {
                    file_id: *id,
                    status: match status {
                        "ok" => SourceStatus::Ok,
                        "missing" => SourceStatus::Missing,
                        _ => SourceStatus::Unreachable,
                    },
                },
            );
        }
        if status == "missing"
            && let Err(err) = moves::suggest_for_missing(state, &file).await
        {
            tracing::warn!(file = %id, error = %err, "moved file detection failed");
        }
        if status == "ok" {
            match external::sync_file(state, &file).await {
                Ok(s) => synced += s,
                Err(err) => tracing::warn!(file = %id, error = %err, "external track sync failed"),
            }
        }
    }
    progress.set(ids.len(), ids.len());
    Ok(Outcome {
        message: format!(
            "{} files checked, {missing} missing, {unreachable} unreachable, {changed} changed (analyzed again), {} external tracks added, {} removed",
            ids.len(),
            synced.added,
            synced.removed
        ),
        result: json!({
            "files": ids.len(),
            "missing": missing,
            "unreachable": unreachable,
            "changed": changed,
            "external_added": synced.added,
            "external_removed": synced.removed
        }),
    })
}

async fn file_failures(state: &AppState, id: Uuid) -> AppResult<i32> {
    Ok(db_files::failed_checks(state.db(), id).await?)
}

async fn update_plugins(state: &AppState, progress: &Progress<'_>) -> AppResult<Outcome> {
    if !state.settings().snapshot().bool(keys::PLUGIN_AUTO_UPDATE) {
        return Ok(Outcome {
            message: "automatic plugin updates are off".into(),
            result: json!({ "key": "plugins_off" }),
        });
    }
    let r = crate::services::plugins::update_all(state, progress).await?;
    let mut message = format!(
        "{} updated, {} up to date, {} skipped",
        r.updated.len(),
        r.up_to_date,
        r.skipped
    );
    for (title, list) in [
        ("updated", &r.updated),
        ("waiting for approval", &r.needs_approval),
        ("failed", &r.failed),
    ] {
        if !list.is_empty() {
            message.push_str(&format!("; {title}: {}", list.join(", ")));
        }
    }
    Ok(Outcome {
        message,
        result: json!({
            "updated": r.updated.len(),
            "up_to_date": r.up_to_date,
            "skipped": r.skipped,
            "needs_approval": r.needs_approval.len(),
            "failed": r.failed.len(),
        }),
    })
}

async fn cleanup(state: &AppState) -> AppResult<Outcome> {
    let now = OffsetDateTime::now_utc();
    let keep_days = state.settings().snapshot().int(keys::JOBS_KEEP_DAYS).max(1);
    let jobs = db_jobs::delete_finished(
        state.db(),
        now - time::Duration::days(keep_days),
        now - time::Duration::days(FAILED_JOBS_DAYS),
    )
    .await?;
    let runs =
        db_tasks::delete_older_than(state.db(), now - time::Duration::days(HISTORY_DAYS)).await?;
    // HLS directories without a live session (e.g. after a server crash)
    let live: HashSet<String> = state
        .hls()
        .ids()
        .into_iter()
        .map(|id| id.to_string())
        .collect();
    let mut leftovers = 0;
    if let Ok(mut entries) = tokio::fs::read_dir(state.config().data_dir.join("hls")).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !live.contains(&name) && tokio::fs::remove_dir_all(entry.path()).await.is_ok() {
                leftovers += 1;
            }
        }
    }
    Ok(Outcome {
        message: format!(
            "{jobs} old jobs, {runs} old task runs and {leftovers} leftover conversion folders removed"
        ),
        result: json!({ "jobs": jobs, "runs": runs, "folders": leftovers }),
    })
}
