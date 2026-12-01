//! Job queue worker (server specification 5.18): retries with backoff, returning interrupted jobs
//! after a restart. Built-in kinds and `JobHandler`s from the extension registry are processed the same way;
//! kinds nobody can handle (e.g. from an uninstalled extension) stay in the queue.
//! Heavy ffmpeg jobs (`gen_audio`) have their own workers (`jobs.concurrency.ffmpeg`),
//! so they do not block metadata refresh.

use std::time::Duration;

use kinovna_db::items;
use kinovna_db::jobs::{self, JobRow};
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::jobs::{JobContext, ProgressReporter};
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::library;
use crate::services::sidecar::{self, GEN_AUDIO};
use crate::state::AppState;

pub const REFRESH_METADATA: &str = "refresh_metadata";

/// Built-in job kinds for metadata workers.
const CORE_KINDS: &[&str] = &[REFRESH_METADATA];
/// Built-in job kinds for ffmpeg workers.
const FFMPEG_KINDS: &[&str] = &[GEN_AUDIO];
/// Pauses before the next attempt (30 s, 5 min, 30 min).
const BACKOFF: &[i64] = &[30, 300, 1800];
const POLL: Duration = Duration::from_secs(2);

fn refresh_payload(item_id: Uuid) -> serde_json::Value {
    json!({ "item_id": item_id })
}

/// Enqueues a metadata refresh of an item (if not already waiting). Returns the job ID, or `None`.
pub async fn enqueue_refresh(state: &AppState, item_id: Uuid) -> AppResult<Option<Uuid>> {
    let payload = refresh_payload(item_id);
    if jobs::is_pending(state.db(), REFRESH_METADATA, &payload).await? {
        return Ok(None);
    }
    let id = jobs::enqueue(
        state.db(),
        REFRESH_METADATA,
        &payload,
        OffsetDateTime::now_utc(),
    )
    .await?;
    Ok(Some(id))
}

/// Refresh of all TMDB titles that are not locked. Returns the number of new jobs.
pub async fn enqueue_refresh_all(state: &AppState) -> AppResult<usize> {
    let mut count = 0;
    for item_id in items::refreshable(state.db()).await? {
        if enqueue_refresh(state, item_id).await?.is_some() {
            count += 1;
        }
    }
    Ok(count)
}

/// Worker group and the job kinds it handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pool {
    /// Metadata and jobs from extensions.
    General,
    /// ffmpeg (`gen_audio`).
    Ffmpeg,
}

fn handled_kinds(state: &AppState, pool: Pool) -> Vec<String> {
    match pool {
        Pool::General => CORE_KINDS
            .iter()
            .map(|k| (*k).to_owned())
            .chain(
                state
                    .extensions()
                    .job_handlers()
                    .map(|h| h.kind().to_owned()),
            )
            .collect(),
        Pool::Ffmpeg => FFMPEG_KINDS.iter().map(|k| (*k).to_owned()).collect(),
    }
}

fn payload_field<'a>(job: &'a JobRow, key: &str) -> AppResult<&'a serde_json::Value> {
    job.payload
        .0
        .get(key)
        .ok_or_else(|| AppError::BadRequest(format!("invalid payload: missing {key}")))
}

fn payload_uuid(job: &JobRow, key: &str) -> AppResult<Uuid> {
    payload_field(job, key)?
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .ok_or_else(|| AppError::BadRequest(format!("invalid payload: {key}")))
}

/// Job progress is written to `jobs.progress` and sent as an event (at most once
/// per second), without blocking the job.
struct DbProgress {
    state: AppState,
    job_id: Uuid,
    job_kind: String,
    last: std::sync::Mutex<Option<std::time::Instant>>,
}

impl ProgressReporter for DbProgress {
    fn report(&self, progress: f64) {
        {
            let mut last = self.last.lock().expect("progress lock");
            if last.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                return;
            }
            *last = Some(std::time::Instant::now());
        }
        self.state.events().publish(
            None,
            EventPayload::JobProgress {
                job_id: self.job_id,
                job_kind: self.job_kind.clone(),
                progress: progress.clamp(0.0, 1.0),
            },
        );
        let db = self.state.db().clone();
        let id = self.job_id;
        tokio::spawn(async move {
            let _ = jobs::set_progress(&db, id, progress.clamp(0.0, 1.0)).await;
        });
    }
}

async fn run(state: &AppState, job: &JobRow) -> AppResult<()> {
    let progress = DbProgress {
        state: state.clone(),
        job_id: job.id,
        job_kind: job.kind.clone(),
        last: std::sync::Mutex::new(None),
    };
    if let Some(handler) = state.extensions().job_handler(&job.kind) {
        let ctx = JobContext {
            job_id: job.id,
            attempt: job.attempts.max(0) as u32,
            progress: &progress,
        };
        return handler
            .run(&ctx, job.payload.0.clone())
            .await
            .map_err(|e| AppError::Unavailable(e.to_string()));
    }
    match job.kind.as_str() {
        REFRESH_METADATA => library::refresh(state, payload_uuid(job, "item_id")?).await,
        GEN_AUDIO => {
            let file_id = payload_uuid(job, "media_file_id")?;
            let stream = payload_field(job, "stream_index")?
                .as_i64()
                .ok_or_else(|| AppError::BadRequest("invalid payload: stream_index".into()))?;
            sidecar::generate(state, file_id, stream as i32, |p| progress.report(p)).await
        }
        other => Err(AppError::BadRequest(format!("unknown job kind {other}"))),
    }
}

async fn process(state: &AppState, job: JobRow) {
    state.events().publish(
        None,
        EventPayload::JobStarted {
            job_id: job.id,
            job_kind: job.kind.clone(),
        },
    );
    let result = run(state, &job).await;
    let now = OffsetDateTime::now_utc();
    let outcome = match &result {
        Ok(()) => {
            state.events().publish(
                None,
                EventPayload::JobFinished {
                    job_id: job.id,
                    job_kind: job.kind.clone(),
                },
            );
            jobs::finish(state.db(), job.id, now).await
        }
        Err(err) => {
            let message = err.to_string();
            // retrying will not help (the title does not exist at the source, invalid data)
            let retry_at = (job.attempts < job.max_attempts && !err.is_permanent()).then(|| {
                let secs = BACKOFF[(job.attempts.max(1) as usize - 1).min(BACKOFF.len() - 1)];
                now + time::Duration::seconds(secs)
            });
            tracing::warn!(job = %job.id, kind = %job.kind, attempt = job.attempts, error = %message, "job failed");
            if retry_at.is_none() {
                state.events().publish(
                    None,
                    EventPayload::JobFailed {
                        job_id: job.id,
                        job_kind: job.kind.clone(),
                        error: message.clone(),
                    },
                );
            }
            jobs::fail(state.db(), job.id, &message, retry_at, now).await
        }
    };
    if let Err(err) = outcome {
        tracing::error!(job = %job.id, error = %err, "cannot store job result");
    }
}

/// Processes one ready job (of any group). `false` = the queue is empty.
pub async fn process_next(state: &AppState) -> AppResult<bool> {
    if process_next_in(state, Pool::General).await? {
        return Ok(true);
    }
    process_next_in(state, Pool::Ffmpeg).await
}

/// Processes one ready job from the group. `false` = nothing to process.
pub async fn process_next_in(state: &AppState, pool: Pool) -> AppResult<bool> {
    let kinds = handled_kinds(state, pool);
    let kinds: Vec<&str> = kinds.iter().map(String::as_str).collect();
    match jobs::claim(state.db(), &kinds, OffsetDateTime::now_utc()).await? {
        Some(job) => {
            process(state, job).await;
            Ok(true)
        }
        None => Ok(false),
    }
}

/// Starts workers (`jobs.concurrency.metadata` and `jobs.concurrency.ffmpeg`).
pub fn spawn_workers(state: AppState) {
    let settings = state.settings().snapshot();
    let pools = [
        (Pool::General, settings.int(keys::JOBS_METADATA).clamp(1, 8)),
        (Pool::Ffmpeg, settings.int(keys::JOBS_FFMPEG).clamp(1, 8)),
    ];
    let startup = state.clone();
    tokio::spawn(async move {
        match jobs::requeue_running(startup.db(), OffsetDateTime::now_utc()).await {
            Ok(n) if n > 0 => tracing::info!(count = n, "interrupted jobs requeued"),
            Ok(_) => {}
            Err(err) => tracing::warn!(error = %err, "cannot requeue interrupted jobs"),
        }
        for (pool, workers) in pools {
            for _ in 0..workers {
                let state = startup.clone();
                tokio::spawn(async move {
                    loop {
                        match process_next_in(&state, pool).await {
                            Ok(true) => {}
                            Ok(false) => tokio::time::sleep(POLL).await,
                            Err(err) => {
                                tracing::warn!(error = %err, "job queue unavailable");
                                tokio::time::sleep(POLL * 5).await;
                            }
                        }
                    }
                });
            }
        }
    });
}
