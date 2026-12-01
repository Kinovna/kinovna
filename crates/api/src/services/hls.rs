//! HLS sessions (server specification 5.12): an in-memory session + the directory `data_dir/hls/{id}/`.
//! ffmpeg is started lazily on the first playlist request, a seek restarts it from the new position,
//! idle sessions are cleaned up by a reaper and processes are killed when the server shuts down.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kinovna_domain::settings::keys;
use kinovna_media::hls::{self, HlsJob, StreamInfo};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::internal::Registration;
use crate::state::AppState;

/// How long to wait for the first segment (ffmpeg start, reading a network source).
const PLAYLIST_TIMEOUT: Duration = Duration::from_secs(30);
/// How long to wait for a segment that ffmpeg has not finished writing yet.
const SEGMENT_TIMEOUT: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(200);
/// How much of ffmpeg's stderr tail to remember for the error message.
const STDERR_TAIL: usize = 4096;
/// Recommended `Retry-After` when the session count is full.
const RETRY_AFTER_SECS: u64 = 30;

pub struct NewSession {
    pub user_id: Uuid,
    pub device_id: Uuid,
    pub file_id: Uuid,
    pub job: HlsJob,
    pub info: StreamInfo,
    /// Source registration on the internal endpoint (lives with the session).
    pub registration: Option<Registration>,
}

struct Run {
    job: HlsJob,
    child: Option<Child>,
    /// ffmpeg finished successfully (the whole file is in the playlist).
    finished: bool,
    stderr: Arc<Mutex<String>>,
}

pub struct Session {
    pub id: Uuid,
    pub user_id: Uuid,
    pub device_id: Uuid,
    pub file_id: Uuid,
    dir: PathBuf,
    info: StreamInfo,
    run: tokio::sync::Mutex<Run>,
    last_access: Mutex<Instant>,
    _registration: Option<Registration>,
}

impl Session {
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn info(&self) -> &StreamInfo {
        &self.info
    }

    fn touch(&self) {
        *self.last_access.lock().expect("hls access lock") = Instant::now();
    }

    fn idle_for(&self) -> Duration {
        self.last_access.lock().expect("hls access lock").elapsed()
    }

    pub async fn start_ms(&self) -> i64 {
        self.run.lock().await.job.start_ms
    }

    /// Starts ffmpeg if it is not running and has not finished the whole file yet.
    async fn ensure_running(&self, ffmpeg: &str) -> AppResult<()> {
        let mut run = self.run.lock().await;
        if let Some(child) = run.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            run.child = None;
            run.finished = status.success();
            if !status.success() {
                tracing::warn!(session = %self.id, %status, stderr = %run.stderr.lock().expect("stderr lock"), "ffmpeg failed");
            }
        }
        if run.child.is_none() && !run.finished {
            spawn(&mut run, &self.dir, ffmpeg, self.id)?;
        }
        Ok(())
    }

    /// Restart from a new position: stops ffmpeg and deletes the existing segments.
    pub async fn restart(&self, start_ms: i64, ffmpeg: &str) -> AppResult<()> {
        self.touch();
        let mut run = self.run.lock().await;
        if let Some(mut child) = run.child.take() {
            let _ = child.kill().await;
        }
        clear_dir(&self.dir).await;
        run.job.start_ms = start_ms.max(0);
        run.finished = false;
        spawn(&mut run, &self.dir, ffmpeg, self.id)
    }

    async fn failure(&self) -> Option<String> {
        let mut run = self.run.lock().await;
        let child = run.child.as_mut()?;
        match child.try_wait() {
            Ok(Some(status)) if !status.success() => {
                let tail = run.stderr.lock().expect("stderr lock").clone();
                Some(if tail.trim().is_empty() {
                    format!("ffmpeg exited with {status}")
                } else {
                    tail.trim().to_owned()
                })
            }
            _ => None,
        }
    }

    async fn running(&self) -> bool {
        let mut run = self.run.lock().await;
        match run.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Playlist with at least one finished segment.
    pub async fn playlist(&self, ffmpeg: &str) -> AppResult<String> {
        self.touch();
        self.ensure_running(ffmpeg).await?;
        let path = self.dir.join(hls::INDEX);
        let deadline = Instant::now() + PLAYLIST_TIMEOUT;
        loop {
            if let Ok(text) = tokio::fs::read_to_string(&path).await
                && hls::segment_count(&text) > 0
            {
                return Ok(text);
            }
            if let Some(error) = self.failure().await {
                return Err(AppError::Unavailable(format!("conversion failed: {error}")));
            }
            if Instant::now() >= deadline {
                return Err(AppError::Unavailable(
                    "conversion is too slow to start".into(),
                ));
            }
            tokio::time::sleep(POLL).await;
        }
    }

    /// Path to a finished segment (waits until ffmpeg finishes writing it).
    pub async fn media_file(&self, name: &str) -> AppResult<PathBuf> {
        self.touch();
        if !hls::is_media_file(name) {
            return Err(AppError::NotFound);
        }
        let path = self.dir.join(name);
        let deadline = Instant::now() + SEGMENT_TIMEOUT;
        loop {
            if tokio::fs::try_exists(&path).await.unwrap_or(false) {
                return Ok(path);
            }
            if !self.running().await || Instant::now() >= deadline {
                return Err(AppError::NotFound);
            }
            tokio::time::sleep(POLL).await;
        }
    }

    async fn stop(&self) {
        let mut run = self.run.lock().await;
        if let Some(mut child) = run.child.take() {
            let _ = child.kill().await;
        }
    }
}

fn spawn(run: &mut Run, dir: &Path, ffmpeg: &str, id: Uuid) -> AppResult<()> {
    let mut child = Command::new(ffmpeg)
        .args(hls::ffmpeg_args(&run.job))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| AppError::Unavailable(format!("ffmpeg could not be started: {e}")))?;
    let tail = Arc::new(Mutex::new(String::new()));
    if let Some(stderr) = child.stderr.take() {
        let tail = Arc::clone(&tail);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tracing::debug!(session = %id, "ffmpeg: {line}");
                let mut t = tail.lock().expect("stderr lock");
                t.push_str(&line);
                t.push('\n');
                if t.len() > STDERR_TAIL {
                    let cut = t.len() - STDERR_TAIL;
                    let cut = (cut..t.len()).find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                    t.drain(..cut);
                }
            }
        });
    }
    tracing::info!(session = %id, start_ms = run.job.start_ms, "hls ffmpeg started");
    run.child = Some(child);
    run.stderr = tail;
    Ok(())
}

async fn clear_dir(dir: &Path) {
    if let Ok(mut entries) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

/// All server sessions.
pub struct HlsSessions {
    root: PathBuf,
    sessions: Mutex<HashMap<Uuid, Arc<Session>>>,
}

impl HlsSessions {
    /// Leftovers from a previous server run are deleted.
    pub fn new(data_dir: &Path) -> Self {
        let root = data_dir.join("hls");
        let _ = std::fs::remove_dir_all(&root);
        Self {
            root,
            sessions: Mutex::default(),
        }
    }

    pub fn get(&self, id: Uuid) -> Option<Arc<Session>> {
        self.sessions.lock().expect("hls lock").get(&id).cloned()
    }

    pub fn ids(&self) -> Vec<Uuid> {
        self.sessions
            .lock()
            .expect("hls lock")
            .keys()
            .copied()
            .collect()
    }

    pub fn count(&self) -> usize {
        self.sessions.lock().expect("hls lock").len()
    }

    /// Creates a session (ffmpeg is not running yet). The previous session of the same device is ended,
    /// a device plays only one thing at a time.
    pub async fn create(&self, new: NewSession, max_sessions: usize) -> AppResult<Arc<Session>> {
        let previous: Vec<Uuid> = self
            .sessions
            .lock()
            .expect("hls lock")
            .values()
            .filter(|s| s.device_id == new.device_id)
            .map(|s| s.id)
            .collect();
        for id in previous {
            self.remove(id).await;
        }
        if self.count() >= max_sessions {
            return Err(AppError::Busy {
                detail: "too many concurrent conversions, try again later".into(),
                retry_after_secs: RETRY_AFTER_SECS,
            });
        }
        let id = Uuid::new_v4();
        let dir = self.root.join(id.to_string());
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(AppError::internal)?;
        let session = Arc::new(Session {
            id,
            user_id: new.user_id,
            device_id: new.device_id,
            file_id: new.file_id,
            dir,
            info: new.info,
            run: tokio::sync::Mutex::new(Run {
                job: new.job,
                child: None,
                finished: false,
                stderr: Arc::default(),
            }),
            last_access: Mutex::new(Instant::now()),
            _registration: new.registration,
        });
        self.sessions
            .lock()
            .expect("hls lock")
            .insert(id, Arc::clone(&session));
        Ok(session)
    }

    /// Stops ffmpeg and deletes the session files.
    pub async fn remove(&self, id: Uuid) -> bool {
        let session = self.sessions.lock().expect("hls lock").remove(&id);
        match session {
            Some(s) => {
                s.stop().await;
                let _ = tokio::fs::remove_dir_all(&s.dir).await;
                tracing::info!(session = %id, "hls session ended");
                true
            }
            None => false,
        }
    }

    /// Ends sessions without a request for longer than `idle`.
    pub async fn reap(&self, idle: Duration) {
        let stale: Vec<Uuid> = self
            .sessions
            .lock()
            .expect("hls lock")
            .values()
            .filter(|s| s.idle_for() >= idle)
            .map(|s| s.id)
            .collect();
        for id in stale {
            self.remove(id).await;
        }
    }

    /// Ends everything (server shutdown).
    pub async fn shutdown(&self) {
        let ids: Vec<Uuid> = self
            .sessions
            .lock()
            .expect("hls lock")
            .keys()
            .copied()
            .collect();
        for id in ids {
            self.remove(id).await;
        }
    }
}

/// Reaper of idle sessions (`hls.session_idle_timeout_seconds`, hot reload).
pub fn spawn_reaper(state: AppState) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(10));
        loop {
            tick.tick().await;
            let idle = state
                .settings()
                .snapshot()
                .int(keys::HLS_IDLE_TIMEOUT)
                .max(10) as u64;
            state.hls().reap(Duration::from_secs(idle)).await;
        }
    });
}
