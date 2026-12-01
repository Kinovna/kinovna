//! File uploads into storage roots (`host.files.upload`): the plugin opens the upload
//! (verifies permissions, the target and creates a temporary file), then the user's browser sends the data
//! in parts directly to the server (`PUT /api/v1/uploads/{id}`).
//!
//! In parts because of proxy limits (Cloudflare accepts at most 100 MB per request) and to allow
//! resuming after an outage: a part is written from `offset`, which must match what the server already has.
//! The temporary file lies next to the target (`.name.kinovna-upload`) and is renamed to the finished one, so that
//! a partially written file never looks complete. Abandoned uploads are deleted after a while.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::error::{AppError, AppResult};

/// An upload with no activity for longer than this is canceled (together with its temporary file).
const IDLE_LIMIT: Duration = Duration::from_secs(6 * 3600);

/// Recommended part size for clients (below the Cloudflare 100 MB limit).
pub const CHUNK_BYTES: u64 = 32 * 1024 * 1024;

/// Upload progress (locked while a part is being written, parts go one after another).
#[derive(Debug)]
struct Progress {
    received: u64,
    touched: Instant,
}

#[derive(Debug)]
pub struct Upload {
    pub id: Uuid,
    pub user_id: Uuid,
    /// ID of the plugin that opened the upload (for the log).
    pub origin: String,
    pub root_id: Uuid,
    pub root_name: String,
    /// Resulting relative path in the root.
    pub rel_path: String,
    pub size: u64,
    tmp: PathBuf,
    target: PathBuf,
    progress: tokio::sync::Mutex<Progress>,
}

/// Upload state after writing a part.
#[derive(Debug, Clone, Copy)]
pub struct Status {
    pub received: u64,
    pub done: bool,
}

/// Open uploads (in memory only: after a server restart the temporary file stays hidden
/// next to the target and a new upload of the same file overwrites it).
#[derive(Default)]
pub struct Uploads {
    open: Mutex<HashMap<Uuid, Arc<Upload>>>,
}

/// Name of the temporary file next to the target.
pub fn temp_name(name: &str) -> String {
    format!(".{name}.kinovna-upload")
}

impl Uploads {
    /// Registers the upload; the temporary file must already exist. Also cleans up abandoned ones.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        &self,
        user_id: Uuid,
        origin: &str,
        root_id: Uuid,
        root_name: String,
        rel_path: String,
        size: u64,
        tmp: PathBuf,
        target: PathBuf,
    ) -> Arc<Upload> {
        let upload = Arc::new(Upload {
            id: Uuid::now_v7(),
            user_id,
            origin: origin.to_owned(),
            root_id,
            root_name,
            rel_path,
            size,
            tmp,
            target,
            progress: tokio::sync::Mutex::new(Progress {
                received: 0,
                touched: Instant::now(),
            }),
        });
        let stale: Vec<Arc<Upload>> = {
            let mut open = self.open.lock().expect("uploads");
            let stale_ids: Vec<Uuid> = open
                .values()
                .filter(|u| {
                    u.progress
                        .try_lock()
                        .is_ok_and(|p| p.touched.elapsed() > IDLE_LIMIT)
                })
                .map(|u| u.id)
                .collect();
            let stale = stale_ids.iter().filter_map(|id| open.remove(id)).collect();
            open.insert(upload.id, Arc::clone(&upload));
            stale
        };
        for u in stale {
            tracing::info!(path = %u.rel_path, "abandoned upload removed");
            tokio::spawn(async move {
                let _ = tokio::fs::remove_file(&u.tmp).await;
            });
        }
        upload
    }

    /// A user's upload (someone else's behaves as if it did not exist).
    pub fn get(&self, id: Uuid, user_id: Uuid) -> AppResult<Arc<Upload>> {
        self.open
            .lock()
            .expect("uploads")
            .get(&id)
            .filter(|u| u.user_id == user_id)
            .cloned()
            .ok_or(AppError::NotFound)
    }

    /// The target is already being uploaded to (a second window, a double click).
    pub fn is_open(&self, root_id: Uuid, rel_path: &str) -> bool {
        self.open
            .lock()
            .expect("uploads")
            .values()
            .any(|u| u.root_id == root_id && u.rel_path == rel_path)
    }

    fn forget(&self, id: Uuid) {
        self.open.lock().expect("uploads").remove(&id);
    }

    pub async fn status(&self, upload: &Upload) -> Status {
        let p = upload.progress.lock().await;
        Status {
            received: p.received,
            done: false,
        }
    }

    /// Cancels the upload and deletes the temporary file.
    pub async fn cancel(&self, upload: &Upload) {
        let _p = upload.progress.lock().await;
        self.forget(upload.id);
        let _ = tokio::fs::remove_file(&upload.tmp).await;
        tracing::info!(plugin = %upload.origin, root = %upload.root_name, path = %upload.rel_path, "upload cancelled");
    }

    /// Writes a part from `offset`. The last part completes the file (renames it to the target).
    pub async fn write(&self, upload: &Upload, offset: u64, body: Body) -> AppResult<Status> {
        let mut p = upload.progress.lock().await;
        if offset != p.received {
            return Err(AppError::Conflict(format!(
                "upload continues at offset {}",
                p.received
            )));
        }
        p.touched = Instant::now();
        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .open(&upload.tmp)
            .await
            .map_err(|e| self.failed(upload, e))?;
        // the remainder of an unfinished part from before is dropped, then write at the end
        file.set_len(offset).await.map_err(AppError::internal)?;
        tokio::io::AsyncSeekExt::seek(&mut file, std::io::SeekFrom::Start(offset))
            .await
            .map_err(AppError::internal)?;
        let mut file = tokio::io::BufWriter::with_capacity(1024 * 1024, file);
        let mut written = offset;
        let mut stream = body.into_data_stream();
        while let Some(chunk) = stream.next().await {
            let chunk =
                chunk.map_err(|e| AppError::BadRequest(format!("upload interrupted: {e}")))?;
            written += chunk.len() as u64;
            if written > upload.size {
                return Err(AppError::BadRequest(format!(
                    "the file is larger than announced ({} bytes)",
                    upload.size
                )));
            }
            file.write_all(&chunk).await.map_err(AppError::internal)?;
        }
        file.flush().await.map_err(AppError::internal)?;
        let file = file.into_inner();
        p.received = written;
        p.touched = Instant::now();
        if written < upload.size {
            return Ok(Status {
                received: written,
                done: false,
            });
        }
        file.sync_all().await.map_err(AppError::internal)?;
        drop(file);
        // the target may have been created otherwise in the meantime: do not overwrite
        if tokio::fs::symlink_metadata(&upload.target).await.is_ok() {
            self.forget(upload.id);
            let _ = tokio::fs::remove_file(&upload.tmp).await;
            return Err(AppError::Conflict(format!(
                "{} already exists",
                upload.rel_path
            )));
        }
        tokio::fs::rename(&upload.tmp, &upload.target)
            .await
            .map_err(AppError::internal)?;
        self.forget(upload.id);
        tracing::info!(
            plugin = %upload.origin,
            root = %upload.root_name,
            path = %upload.rel_path,
            bytes = upload.size,
            "plugin uploaded file"
        );
        Ok(Status {
            received: written,
            done: true,
        })
    }

    /// The temporary file disappeared (cleanup, manual intervention): the upload cannot be completed.
    fn failed(&self, upload: &Upload, err: std::io::Error) -> AppError {
        if err.kind() == std::io::ErrorKind::NotFound {
            self.forget(upload.id);
            AppError::Gone("the upload was cancelled".into())
        } else {
            AppError::internal(err)
        }
    }
}
