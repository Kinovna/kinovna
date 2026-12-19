//! Files in storage roots for plugins (`host.files.*`, permission `files.read`/`files.write`):
//! browsing, reading content (preview), writing (editor), media analysis and changes.
//!
//! Every path goes through the core path check (`resolve_in_root`: no `..`, absolute paths or
//! symlinks outside). Writes only to roots marked writable; deleting a library file
//! removes its version from the title and a move is propagated to title versions. Every change is logged with the plugin ID.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use futures_util::future::BoxFuture;
use kinovna_db::roots::{self, LibraryFile, RootRow};
use kinovna_domain::paths::{PathError, resolve_in_root, split_rel_path};
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::files::{
    ExternalTrackFile, FileContent, FileEntry, FileTarget, FilesHost, LibraryLink, MediaInfo,
    MediaStream, StorageRoot, SubtitleText, UploadTicket,
};
use kinovna_extensions::source::SourceStatus;
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::AppError;
use crate::routes::admin_sources::find_external;
use crate::services::{analysis, sources};
use crate::state::AppState;

pub struct HostFiles(pub AppState);

fn db_error(err: sqlx::Error) -> ExtError {
    ExtError::Other(err.to_string())
}

fn path_error(err: PathError) -> ExtError {
    match err {
        PathError::NotFound => ExtError::NotFound,
        PathError::RootUnavailable => ExtError::Unavailable(err.to_string()),
        other => ExtError::Invalid(other.to_string()),
    }
}

/// System and hidden items (dotfiles, Synology `@eaDir`…) are not shown.
fn hidden(name: &str) -> bool {
    name.starts_with('.') || name.starts_with('@') || name.eq_ignore_ascii_case("Thumbs.db")
}

/// Normalized relative path (`a/b`), empty = root.
fn normalize(path: &str) -> ExtResult<String> {
    Ok(split_rel_path(path).map_err(path_error)?.join("/"))
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn link(file: &LibraryFile) -> LibraryLink {
    LibraryLink {
        item_id: file.item_id,
        file_id: file.file_id,
        title: file.title.clone(),
    }
}

async fn entry(path: &Path, rel: &str, library: Option<LibraryLink>) -> ExtResult<FileEntry> {
    let meta = tokio::fs::metadata(path).await?;
    let name = rel.rsplit('/').next().unwrap_or_default().to_owned();
    Ok(FileEntry {
        name,
        path: rel.to_owned(),
        dir: meta.is_dir(),
        size: meta.is_file().then_some(meta.len()),
        modified: meta.modified().ok().map(OffsetDateTime::from),
        library: if meta.is_dir() { None } else { library },
    })
}

/// Copy of a file or a whole folder (move between disks).
fn copy_tree<'a>(from: &'a Path, to: &'a Path) -> BoxFuture<'a, std::io::Result<()>> {
    Box::pin(async move {
        let meta = tokio::fs::symlink_metadata(from).await?;
        if meta.is_dir() {
            tokio::fs::create_dir(to).await?;
            let mut dir = tokio::fs::read_dir(from).await?;
            while let Some(child) = dir.next_entry().await? {
                copy_tree(&child.path(), &to.join(child.file_name())).await?;
            }
            Ok(())
        } else if meta.is_file() {
            tokio::fs::copy(from, to).await.map(|_| ())
        } else {
            // symlinks and special files are not copied (they could lead outside the root)
            Err(std::io::Error::new(
                ErrorKind::Unsupported,
                format!("cannot copy {}", from.display()),
            ))
        }
    })
}

/// After a move: versions at the new path that exist but are marked missing go back to
/// `ok`; found files that are already in the library are dropped. Returns the number of fixed versions.
async fn restore_moved(state: &AppState, root: &RootRow, rel: &str) -> usize {
    if let Err(err) = roots::delete_pending_under(state.db(), root.id, rel).await {
        tracing::warn!(error = %err, path = rel, "pending files after move not cleaned");
    }
    let missing = match roots::missing_under(state.db(), root.id, rel).await {
        Ok(rows) => rows,
        Err(err) => {
            tracing::warn!(error = %err, path = rel, "library files after move not checked");
            return 0;
        }
    };
    let mut restored = 0;
    for (id, item_id, path) in missing {
        let exists = HostFiles::existing(root, &path).is_ok_and(|full| full.is_file());
        if !exists {
            continue;
        }
        let now = OffsetDateTime::now_utc();
        if let Err(err) = kinovna_db::files::set_check_result(state.db(), id, "ok", 0, now).await {
            tracing::warn!(file = %id, error = %err, "moved library file not restored");
            continue;
        }
        restored += 1;
        state.events().publish(
            None,
            EventPayload::FileStatusChanged {
                file_id: id,
                status: SourceStatus::Ok,
            },
        );
        state
            .events()
            .publish(None, EventPayload::ItemUpdated { item_id });
    }
    restored
}

impl HostFiles {
    async fn root(&self, id: Uuid) -> ExtResult<RootRow> {
        roots::get(self.0.db(), id)
            .await
            .map_err(db_error)?
            .filter(|r| r.active)
            .ok_or(ExtError::NotFound)
    }

    async fn writable_root(&self, id: Uuid) -> ExtResult<RootRow> {
        let root = self.root(id).await?;
        if !root.writable {
            return Err(ExtError::Unauthorized(format!(
                "storage root {} is read-only",
                root.name
            )));
        }
        Ok(root)
    }

    /// Existing item in the root.
    fn existing(root: &RootRow, rel: &str) -> ExtResult<PathBuf> {
        resolve_in_root(Path::new(&root.mount_path), rel).map_err(path_error)
    }

    /// New item: the parent must exist (and lie in the root), the name is a single ordinary segment
    /// and the target does not exist yet.
    async fn new_path(root: &RootRow, rel: &str) -> ExtResult<PathBuf> {
        let (parent, name) = match rel.rsplit_once('/') {
            Some((parent, name)) => (parent, name),
            None => ("", rel),
        };
        if name.is_empty()
            || !matches!(
                Path::new(name).components().collect::<Vec<_>>().as_slice(),
                [Component::Normal(_)]
            )
        {
            return Err(ExtError::Invalid("invalid name".into()));
        }
        let path = Self::existing(root, parent)?.join(name);
        if tokio::fs::symlink_metadata(&path).await.is_ok() {
            return Err(ExtError::Invalid(format!("{rel} already exists")));
        }
        Ok(path)
    }
}

impl HostFiles {
    /// Folder `rel` in the root; missing parts of the path are created (each through the path check).
    pub(crate) async fn ensure_dir(root: &RootRow, rel: &str) -> ExtResult<PathBuf> {
        let mut current = String::new();
        let mut dir = Self::existing(root, "")?;
        for segment in rel.split('/').filter(|s| !s.is_empty()) {
            current = join(&current, segment);
            dir = match Self::existing(root, &current) {
                Ok(path) => {
                    if !tokio::fs::metadata(&path).await?.is_dir() {
                        return Err(ExtError::Invalid(format!("{current} is not a folder")));
                    }
                    path
                }
                Err(ExtError::NotFound) => {
                    let path = Self::new_path(root, &current).await?;
                    tokio::fs::create_dir(&path).await?;
                    path
                }
                Err(e) => return Err(e),
            };
        }
        Ok(dir)
    }
}

#[async_trait]
impl FilesHost for HostFiles {
    async fn roots(&self) -> ExtResult<Vec<StorageRoot>> {
        Ok(roots::list(self.0.db())
            .await
            .map_err(db_error)?
            .into_iter()
            .filter(|r| r.active)
            .map(|r| StorageRoot {
                id: r.id,
                name: r.name,
                writable: r.writable,
                path: r.mount_path,
            })
            .collect())
    }

    async fn list(&self, root_id: Uuid, path: &str) -> ExtResult<Vec<FileEntry>> {
        let root = self.root(root_id).await?;
        let rel = normalize(path)?;
        let dir = Self::existing(&root, &rel)?;
        let library: HashMap<String, LibraryLink> =
            roots::library_files_in(self.0.db(), root_id, &rel)
                .await
                .map_err(db_error)?
                .iter()
                .map(|f| (f.rel_path.clone(), link(f)))
                .collect();
        let mut out = Vec::new();
        let mut read = tokio::fs::read_dir(&dir).await?;
        while let Some(child) = read.next_entry().await? {
            let name = child.file_name().to_string_lossy().into_owned();
            if hidden(&name) {
                continue;
            }
            let child_rel = join(&rel, &name);
            // an ordinary item lies in an (already verified) folder; the path check is needed only for a symlink,
            // which could lead outside the root (it is not shown). This saves canonicalizing every
            // item, which is slow on NFS for large folders.
            let path = if child.file_type().await.is_ok_and(|t| t.is_symlink()) {
                let Ok(path) = Self::existing(&root, &child_rel) else {
                    continue;
                };
                path
            } else {
                child.path()
            };
            let linked = library.get(&child_rel).cloned();
            if let Ok(e) = entry(&path, &child_rel, linked).await {
                out.push(e);
            }
        }
        out.sort_by(|a, b| {
            b.dir
                .cmp(&a.dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        Ok(out)
    }

    async fn stat(&self, root_id: Uuid, path: &str) -> ExtResult<FileEntry> {
        let root = self.root(root_id).await?;
        let rel = normalize(path)?;
        let full = Self::existing(&root, &rel)?;
        let library = roots::library_files_in(self.0.db(), root_id, &rel)
            .await
            .map_err(db_error)?
            .iter()
            .find(|f| f.rel_path == rel)
            .map(link);
        entry(&full, &rel, library).await
    }

    async fn mkdir(&self, origin: &str, root_id: Uuid, path: &str) -> ExtResult<FileEntry> {
        let root = self.writable_root(root_id).await?;
        let rel = normalize(path)?;
        let full = Self::new_path(&root, &rel).await?;
        tokio::fs::create_dir(&full).await?;
        tracing::info!(plugin = origin, root = %root.name, path = %rel, "plugin created folder");
        entry(&full, &rel, None).await
    }

    async fn move_to(
        &self,
        origin: &str,
        from: FileTarget,
        to: FileTarget,
    ) -> ExtResult<FileEntry> {
        let source_root = self.writable_root(from.root_id).await?;
        let target_root = self.writable_root(to.root_id).await?;
        let from_rel = normalize(&from.path)?;
        let to_rel = normalize(&to.path)?;
        if from_rel.is_empty() {
            return Err(ExtError::Invalid(
                "the storage root itself cannot be moved".into(),
            ));
        }
        let source = Self::existing(&source_root, &from_rel)?;
        let target = Self::new_path(&target_root, &to_rel).await?;
        if target.starts_with(&source) {
            return Err(ExtError::Invalid(
                "a folder cannot be moved into itself".into(),
            ));
        }
        match tokio::fs::rename(&source, &target).await {
            Ok(()) => {}
            // another disk: copy and delete the original (the original stays if the copy fails)
            Err(e) if e.kind() == ErrorKind::CrossesDevices => {
                if let Err(err) = copy_tree(&source, &target).await {
                    let _ = if tokio::fs::metadata(&target).await.is_ok_and(|m| m.is_dir()) {
                        tokio::fs::remove_dir_all(&target).await
                    } else {
                        tokio::fs::remove_file(&target).await
                    };
                    return Err(err.into());
                }
                if tokio::fs::metadata(&source).await?.is_dir() {
                    tokio::fs::remove_dir_all(&source).await?;
                } else {
                    tokio::fs::remove_file(&source).await?;
                }
            }
            Err(e) => return Err(e.into()),
        }
        // title versions and external tracks to the new location
        let mut conn = self.0.db().acquire().await.map_err(db_error)?;
        let moved =
            roots::move_library_paths(&mut conn, from.root_id, &from_rel, to.root_id, &to_rel)
                .await
                .map_err(db_error)?;
        drop(conn);
        // the change watcher may have marked a version missing when the original disappeared (copy between
        // disks) and created the new file as found; now, and again shortly after for delayed events
        let restored = restore_moved(&self.0, &target_root, &to_rel).await;
        if moved > 0 {
            let (state, root, rel) = (self.0.clone(), target_root.clone(), to_rel.clone());
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                restore_moved(&state, &root, &rel).await;
            });
        }
        tracing::info!(
            plugin = origin,
            from_root = %source_root.name,
            from = %from_rel,
            to_root = %target_root.name,
            to = %to_rel,
            library_files = moved,
            restored,
            "plugin moved"
        );
        self.stat(to.root_id, &to_rel).await
    }

    async fn delete(
        &self,
        origin: &str,
        root_id: Uuid,
        path: &str,
        recursive: bool,
    ) -> ExtResult<()> {
        let root = self.writable_root(root_id).await?;
        let rel = normalize(path)?;
        if rel.is_empty() {
            return Err(ExtError::Invalid(
                "the storage root itself cannot be deleted".into(),
            ));
        }
        let full = Self::existing(&root, &rel)?;
        if tokio::fs::metadata(&full).await?.is_dir() {
            if recursive {
                tokio::fs::remove_dir_all(&full).await?;
            } else {
                tokio::fs::remove_dir(&full).await?;
            }
        } else {
            tokio::fs::remove_file(&full).await?;
        }
        // the file is gone: title versions at that path are removed from the library (the title stays)
        let mut conn = self.0.db().acquire().await.map_err(db_error)?;
        let items = roots::remove_library_paths(&mut conn, root_id, &rel)
            .await
            .map_err(db_error)?;
        for &item_id in &items {
            self.0
                .events()
                .publish(None, EventPayload::ItemUpdated { item_id });
        }
        tracing::info!(
            plugin = origin,
            root = %root.name,
            path = %rel,
            recursive,
            library_items = items.len(),
            "plugin deleted"
        );
        Ok(())
    }

    async fn read(&self, root_id: Uuid, path: &str, max_bytes: u64) -> ExtResult<FileContent> {
        use tokio::io::AsyncReadExt;
        let root = self.root(root_id).await?;
        let rel = normalize(path)?;
        let full = Self::existing(&root, &rel)?;
        let meta = tokio::fs::metadata(&full).await?;
        if !meta.is_file() {
            return Err(ExtError::Invalid(format!("{rel} is not a file")));
        }
        let mut data = Vec::new();
        tokio::fs::File::open(&full)
            .await?
            .take(max_bytes)
            .read_to_end(&mut data)
            .await?;
        Ok(FileContent {
            size: meta.len(),
            truncated: meta.len() > data.len() as u64,
            data_base64: base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &data),
        })
    }

    async fn write(
        &self,
        origin: &str,
        root_id: Uuid,
        path: &str,
        data: Vec<u8>,
    ) -> ExtResult<FileEntry> {
        let root = self.writable_root(root_id).await?;
        let rel = normalize(path)?;
        if rel.is_empty() {
            return Err(ExtError::Invalid("a file name is required".into()));
        }
        if roots::has_library_files_at(self.0.db(), root_id, &rel)
            .await
            .map_err(db_error)?
        {
            return Err(ExtError::Invalid(
                "the library uses this file; it cannot be changed here".into(),
            ));
        }
        let full = match Self::existing(&root, &rel) {
            Ok(full) => {
                if !tokio::fs::metadata(&full).await?.is_file() {
                    return Err(ExtError::Invalid(format!("{rel} is not a file")));
                }
                full
            }
            Err(ExtError::NotFound) => Self::new_path(&root, &rel).await?,
            Err(e) => return Err(e),
        };
        // write next to it and rename: a partially written file never replaces the original
        let name = full
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let tmp = full.with_file_name(format!(".{name}.kinovna-tmp"));
        let size = data.len();
        if let Err(err) = tokio::fs::write(&tmp, data).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(err.into());
        }
        if let Err(err) = tokio::fs::rename(&tmp, &full).await {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(err.into());
        }
        tracing::info!(plugin = origin, root = %root.name, path = %rel, bytes = size, "plugin wrote file");
        entry(&full, &rel, None).await
    }

    async fn upload(
        &self,
        origin: &str,
        user_id: Uuid,
        target: FileTarget,
        size: u64,
    ) -> ExtResult<UploadTicket> {
        let root = self.writable_root(target.root_id).await?;
        let rel = normalize(&target.path)?;
        let (parent, name) = rel.rsplit_once('/').unwrap_or(("", rel.as_str()));
        if name.is_empty() {
            return Err(ExtError::Invalid("a file name is required".into()));
        }
        if self.0.uploads().is_open(root.id, &rel) {
            return Err(ExtError::Invalid(format!(
                "{rel} is already being uploaded"
            )));
        }
        let dir = Self::ensure_dir(&root, parent).await?;
        let full = Self::new_path(&root, &rel).await?;
        let tmp = dir.join(crate::services::uploads::temp_name(name));
        // also overwrites a leftover of an upload interrupted by a server restart
        tokio::fs::File::create(&tmp).await?;
        let upload = self.0.uploads().open(
            user_id,
            origin,
            root.id,
            root.name.clone(),
            rel.clone(),
            size,
            tmp,
            full,
        );
        tracing::info!(plugin = origin, root = %root.name, path = %rel, bytes = size, "plugin started upload");
        Ok(UploadTicket {
            id: upload.id,
            path: rel,
            size,
        })
    }

    async fn subtitle_text(&self, track_ref: &str) -> ExtResult<SubtitleText> {
        let track = crate::services::subtitles::TrackRef::parse(track_ref)
            .ok_or_else(|| ExtError::Invalid(format!("invalid track {track_ref}")))?;
        let (format, text) = crate::services::subtitles::track_text(&self.0, track)
            .await
            .map_err(AppError::into_ext)?;
        Ok(SubtitleText {
            format: format.to_owned(),
            text,
        })
    }

    async fn media_info(&self, root_id: Uuid, path: &str) -> ExtResult<MediaInfo> {
        let root = self.root(root_id).await?;
        let rel = normalize(path)?;
        Self::existing(&root, &rel)?;
        let prepared = sources::prepare_local(&self.0, &root, &rel, None)
            .await
            .map_err(AppError::into_ext)?;
        let name = prepared.info.file_name.clone();
        let probe = analysis::run(&self.0, Arc::clone(&prepared.source), name.as_deref())
            .await
            .map_err(|e| ExtError::Invalid(e.to_string()))?;
        let a = probe.analysis;
        Ok(MediaInfo {
            container: a.container,
            duration_ms: a.duration_ms,
            bitrate: a.bitrate,
            chapters: a.chapters_count,
            streams: a
                .streams
                .iter()
                .map(|s| MediaStream {
                    index: s.stream_index,
                    kind: s.kind().as_str().to_owned(),
                    codec: s.codec.clone(),
                    codec_name: s.codec_commercial.clone(),
                    language: s.language.clone(),
                    title: s.title.clone(),
                    bitrate: s.bitrate,
                    width: s.width,
                    height: s.height,
                    frame_rate: s.frame_rate,
                    bit_depth: s.bit_depth,
                    hdr: s
                        .hdr_formats
                        .iter()
                        .map(|h| h.as_str().to_owned())
                        .collect(),
                    channels: s.channels,
                    channel_layout: s.channel_layout.clone(),
                    sample_rate: s.sample_rate,
                    default: s.is_default,
                    forced: s.is_forced,
                    sdh: s.is_sdh,
                    commentary: s.is_commentary,
                })
                .collect(),
            external: find_external(&root, &rel)
                .into_iter()
                .map(|t| ExternalTrackFile {
                    path: t.rel_path,
                    kind: t.kind,
                    codec: t.codec,
                    language: t.language,
                    forced: t.is_forced,
                    sdh: t.is_sdh,
                })
                .collect(),
        })
    }
}
