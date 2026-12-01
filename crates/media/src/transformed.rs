//! `TransformedSource`: a source with a transformed header (server specification 5.24).
//!
//! Wraps any `SourceProvider`. Ranges are in the coordinates of the decrypted file.
//! A range outside the header is a pure passthrough, a range reaching into the header returns a slice
//! of the decoded header and possibly continues with a passthrough. The decoded header is kept only
//! in memory (LRU), never on disk, and never logged.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, TryStreamExt, stream};
use kinovna_domain::range::{HeadLayout, Span};
use kinovna_extensions::source::{ByteRange, ByteStream, SourceInfo, SourceProvider, StoredSource};
use kinovna_extensions::transform::{StreamTransform, TransformConfig};
use kinovna_extensions::{ExtError, ExtResult};
use lru::LruCache;
use uuid::Uuid;

/// How many bytes from the start of the source go to `layout` and `detect`.
pub const PROBE_HEAD_LEN: u64 = 64 * 1024;
/// Upper bound of the encoded header (memory protection against a faulty implementation).
const MAX_HEAD_LEN: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct DecodedHead {
    pub layout: HeadLayout,
    head: Bytes,
}

type CacheKey = (Uuid, String);

/// Shared LRU cache of decoded headers. Key: `media_file_id` + source version (ETag or size).
pub struct HeadCache {
    entries: Mutex<LruCache<CacheKey, Arc<DecodedHead>>>,
}

impl HeadCache {
    pub fn new(capacity: usize) -> Self {
        let capacity = NonZeroUsize::new(capacity.max(1)).expect("non-zero");
        Self {
            entries: Mutex::new(LruCache::new(capacity)),
        }
    }

    fn get(&self, key: &CacheKey) -> Option<Arc<DecodedHead>> {
        self.entries
            .lock()
            .expect("head cache lock")
            .get(key)
            .cloned()
    }

    fn put(&self, key: CacheKey, value: Arc<DecodedHead>) {
        self.entries
            .lock()
            .expect("head cache lock")
            .put(key, value);
    }

    pub fn len(&self) -> usize {
        self.entries.lock().expect("head cache lock").len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Loads a range from the source into memory (only for small regions: the header).
pub async fn read_range(
    provider: &dyn SourceProvider,
    src: &StoredSource,
    start: u64,
    end: u64,
) -> ExtResult<Bytes> {
    let mut out = BytesMut::with_capacity((end - start + 1) as usize);
    let mut stream = provider
        .open(
            src,
            Some(ByteRange {
                start,
                end: Some(end),
            }),
        )
        .await?;
    while let Some(chunk) = stream.next().await {
        out.extend_from_slice(&chunk?);
    }
    Ok(out.freeze())
}

fn source_info(src: &StoredSource) -> SourceInfo {
    SourceInfo {
        size: src.size,
        supports_range: true,
        content_type: None,
        etag: src.etag.clone(),
        modified_at: None,
        file_name: None,
        warnings: Vec::new(),
    }
}

#[derive(Clone)]
pub struct TransformedSource {
    inner: Arc<dyn SourceProvider>,
    transform: Arc<dyn StreamTransform>,
    config: TransformConfig,
    cache: Arc<HeadCache>,
}

impl TransformedSource {
    pub fn new(
        inner: Arc<dyn SourceProvider>,
        transform: Arc<dyn StreamTransform>,
        config: TransformConfig,
        cache: Arc<HeadCache>,
    ) -> Self {
        Self {
            inner,
            transform,
            config,
            cache,
        }
    }

    pub fn transform_id(&self) -> &str {
        self.transform.id()
    }

    fn cache_key(src: &StoredSource) -> CacheKey {
        let version = src
            .etag
            .clone()
            .unwrap_or_else(|| format!("size:{}", src.size.unwrap_or_default()));
        (src.media_file_id, version)
    }

    /// Layout and decoded header (from the cache, or loaded and decoded).
    pub async fn head(&self, src: &StoredSource) -> ExtResult<Arc<DecodedHead>> {
        let key = Self::cache_key(src);
        if let Some(hit) = self.cache.get(&key) {
            return Ok(hit);
        }
        let size = src
            .size
            .ok_or_else(|| ExtError::Invalid("source size is unknown".into()))?;
        let probe = if size == 0 {
            Bytes::new()
        } else {
            read_range(self.inner.as_ref(), src, 0, size.min(PROBE_HEAD_LEN) - 1).await?
        };
        let declared = self
            .transform
            .layout(&self.config, &source_info(src), &probe)
            .await?;
        if declared.encoded_head_len > MAX_HEAD_LEN || declared.decoded_head_len > MAX_HEAD_LEN {
            return Err(ExtError::Invalid(
                "transform declares a header that is too large".into(),
            ));
        }
        let layout = HeadLayout::new(size, declared.encoded_head_len, declared.decoded_head_len)
            .map_err(|e| ExtError::Invalid(e.to_string()))?;
        let encoded = if layout.encoded_head_len <= probe.len() as u64 {
            probe.slice(..layout.encoded_head_len as usize)
        } else {
            read_range(self.inner.as_ref(), src, 0, layout.encoded_head_len - 1).await?
        };
        let decoded = if encoded.is_empty() {
            Vec::new()
        } else {
            self.transform.decode_head(&self.config, &encoded).await?
        };
        if decoded.len() as u64 != layout.decoded_head_len {
            return Err(ExtError::Invalid(format!(
                "transform returned {} B instead of {} B",
                decoded.len(),
                layout.decoded_head_len
            )));
        }
        let head = Arc::new(DecodedHead {
            layout,
            head: Bytes::from(decoded),
        });
        self.cache.put(key, Arc::clone(&head));
        Ok(head)
    }

    /// Size after the transform.
    pub async fn plain_size(&self, src: &StoredSource) -> ExtResult<u64> {
        Ok(self.head(src).await?.layout.plain_size())
    }

    /// Reads a range in the coordinates of the decrypted file (`None` = the whole file).
    pub async fn open(&self, src: &StoredSource, span: Option<Span>) -> ExtResult<ByteStream> {
        let head = self.head(src).await?;
        let plain = head.layout.plain_size();
        if plain == 0 {
            return Ok(Box::pin(stream::empty()));
        }
        let span = span.unwrap_or(Span {
            start: 0,
            end: plain - 1,
        });
        if span.start > span.end || span.end >= plain {
            return Err(ExtError::Invalid("range is outside the file".into()));
        }
        let plan = head.layout.plan(span);
        let head_part = plan
            .head
            .map(|h| head.head.slice(h.start as usize..=h.end as usize))
            .filter(|b| !b.is_empty());
        let head_stream = stream::iter(head_part.map(Ok::<_, std::io::Error>));
        match plan.tail {
            Some(tail) => {
                let rest = self
                    .inner
                    .open(
                        src,
                        Some(ByteRange {
                            start: tail.start,
                            end: Some(tail.end),
                        }),
                    )
                    .await?;
                Ok(Box::pin(head_stream.chain(rest)))
            }
            None => Ok(Box::pin(head_stream)),
        }
    }

    /// Detection by the first bytes (rules with `auto_detect`).
    pub async fn detects(
        transform: &dyn StreamTransform,
        provider: &dyn SourceProvider,
        src: &StoredSource,
    ) -> bool {
        let Some(size) = src.size.filter(|s| *s > 0) else {
            return false;
        };
        match read_range(provider, src, 0, size.min(PROBE_HEAD_LEN) - 1).await {
            Ok(head) => transform.detect(&head),
            Err(_) => false,
        }
    }
}

/// Loads the whole stream into memory (tests, small files).
pub async fn collect(stream: ByteStream) -> std::io::Result<Vec<u8>> {
    stream
        .try_fold(Vec::new(), |mut acc, chunk| async move {
            acc.extend_from_slice(&chunk);
            Ok(acc)
        })
        .await
}

#[cfg(test)]
mod tests;
