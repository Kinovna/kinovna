//! Local file in a storage root. Every access goes through `resolve_in_root`
//! (closed core, server specification 5.4).

use std::io::SeekFrom;
use std::path::{Path, PathBuf};

use kinovna_domain::paths::{PathError, resolve_in_root};
use kinovna_extensions::source::{
    ByteRange, ByteStream, FfmpegInput, SourceHealth, SourceInfo, SourceProvider, SourceSpec,
    SourceStatus, StoredSource,
};
use kinovna_extensions::types::JsonSchema;
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

pub const KIND: &str = "local";
const CHUNK: usize = 256 * 1024;

/// Local source configuration. `mount_path` is filled in by the core from `storage_roots` (the client never provides it).
#[derive(Debug, Deserialize)]
struct LocalConfig {
    mount_path: PathBuf,
    rel_path: String,
}

impl LocalConfig {
    fn parse(config: &serde_json::Value) -> ExtResult<Self> {
        serde_json::from_value(config.clone())
            .map_err(|_| ExtError::Invalid("invalid local source config".into()))
    }

    fn resolve(&self) -> ExtResult<PathBuf> {
        resolve_in_root(&self.mount_path, &self.rel_path).map_err(|e| match e {
            PathError::NotFound => ExtError::NotFound,
            PathError::RootUnavailable => ExtError::Unavailable(e.to_string()),
            _ => ExtError::Invalid(e.to_string()),
        })
    }
}

fn file_name(rel_path: &str) -> Option<String> {
    rel_path
        .rsplit('/')
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

async fn info(path: &Path, rel_path: &str) -> ExtResult<SourceInfo> {
    let meta = tokio::fs::metadata(path).await?;
    if !meta.is_file() {
        return Err(ExtError::Invalid("path is not a file".into()));
    }
    let modified_at = meta
        .modified()
        .ok()
        .map(|m| time::OffsetDateTime::from(m).unix_timestamp());
    Ok(SourceInfo {
        size: Some(meta.len()),
        supports_range: true,
        content_type: None,
        etag: None,
        modified_at,
        file_name: file_name(rel_path),
        warnings: Vec::new(),
    })
}

pub struct LocalSource;

#[async_trait]
impl SourceProvider for LocalSource {
    fn kind(&self) -> &str {
        KIND
    }

    fn config_schema(&self) -> JsonSchema {
        JsonSchema(json!({
            "type": "object",
            "required": ["root_id", "rel_path"],
            "properties": {
                "root_id": { "type": "string", "format": "uuid", "title": "Storage root" },
                "rel_path": { "type": "string", "title": "Path within root" }
            }
        }))
    }

    async fn validate(&self, spec: &SourceSpec) -> ExtResult<SourceInfo> {
        let cfg = LocalConfig::parse(&spec.config)?;
        info(&cfg.resolve()?, &cfg.rel_path).await
    }

    async fn open(&self, src: &StoredSource, range: Option<ByteRange>) -> ExtResult<ByteStream> {
        let cfg = LocalConfig::parse(&src.config)?;
        let mut file = tokio::fs::File::open(cfg.resolve()?).await?;
        let reader: Box<dyn tokio::io::AsyncRead + Send + Unpin> = match range {
            None => Box::new(file),
            Some(ByteRange { start, end }) => {
                file.seek(SeekFrom::Start(start)).await?;
                match end {
                    Some(end) => Box::new(file.take(end.saturating_sub(start) + 1)),
                    None => Box::new(file),
                }
            }
        };
        Ok(Box::pin(ReaderStream::with_capacity(reader, CHUNK)))
    }

    fn ffmpeg_input(&self, src: &StoredSource) -> ExtResult<FfmpegInput> {
        let cfg = LocalConfig::parse(&src.config)?;
        let path = cfg.resolve()?;
        Ok(FfmpegInput {
            input: path.to_string_lossy().into_owned(),
            pre_input_args: Vec::new(),
            is_network: false,
        })
    }

    async fn health(&self, src: &StoredSource) -> ExtResult<SourceHealth> {
        let cfg = LocalConfig::parse(&src.config)?;
        let path = match cfg.resolve() {
            Ok(p) => p,
            Err(ExtError::NotFound) => {
                return Ok(SourceHealth {
                    status: SourceStatus::Missing,
                    changed: false,
                    info: None,
                });
            }
            Err(e) => return Err(e),
        };
        let info = info(&path, &cfg.rel_path).await?;
        Ok(SourceHealth {
            status: SourceStatus::Ok,
            changed: info.size != src.size,
            info: Some(info),
        })
    }
}

#[cfg(test)]
mod tests {
    use futures_util::TryStreamExt;
    use uuid::Uuid;

    use super::*;

    fn stored(root: &Path, rel: &str, size: Option<u64>) -> StoredSource {
        StoredSource {
            media_file_id: Uuid::nil(),
            kind: KIND.into(),
            config: json!({ "mount_path": root, "rel_path": rel }),
            size,
            etag: None,
        }
    }

    async fn read(stream: ByteStream) -> Vec<u8> {
        stream
            .try_fold(Vec::new(), |mut acc, c| async move {
                acc.extend_from_slice(&c);
                Ok(acc)
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn reads_ranges() {
        let dir = tempfile::tempdir().unwrap();
        let data: Vec<u8> = (0..=255u8).cycle().take(1000).collect();
        std::fs::create_dir(dir.path().join("Filmy")).unwrap();
        std::fs::write(dir.path().join("Filmy/film.mkv"), &data).unwrap();
        let src = stored(dir.path(), "Filmy/film.mkv", Some(1000));

        assert_eq!(
            read(LocalSource.open(&src, None).await.unwrap()).await,
            data
        );
        let part = LocalSource
            .open(
                &src,
                Some(ByteRange {
                    start: 10,
                    end: Some(19),
                }),
            )
            .await
            .unwrap();
        assert_eq!(read(part).await, data[10..20]);
        let tail = LocalSource
            .open(
                &src,
                Some(ByteRange {
                    start: 990,
                    end: None,
                }),
            )
            .await
            .unwrap();
        assert_eq!(read(tail).await, data[990..]);

        let spec = SourceSpec {
            kind: KIND.into(),
            config: src.config.clone(),
        };
        let info = LocalSource.validate(&spec).await.unwrap();
        assert_eq!(info.size, Some(1000));
        assert_eq!(info.file_name.as_deref(), Some("film.mkv"));
    }

    #[tokio::test]
    async fn traversal_is_rejected_and_missing_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let bad = stored(dir.path(), "../etc/passwd", None);
        assert!(matches!(
            LocalSource.open(&bad, None).await,
            Err(ExtError::Invalid(_))
        ));
        let missing = stored(dir.path(), "nic.mkv", Some(5));
        let health = LocalSource.health(&missing).await.unwrap();
        assert_eq!(health.status, SourceStatus::Missing);
    }
}
