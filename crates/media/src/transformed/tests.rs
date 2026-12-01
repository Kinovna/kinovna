//! `TransformedSource` over an in-memory source: the result must be byte-identical to the original
//! for all range shapes (server specification 5.23).

use std::sync::atomic::{AtomicUsize, Ordering};

use kinovna_builtin_transforms::{XorHeader, XorHeaderPadded, encode_padded, xor};
use kinovna_domain::range::{RangeRequest, parse_range};
use kinovna_extensions::async_trait;
use kinovna_extensions::source::{FfmpegInput, SourceHealth, SourceSpec};
use kinovna_extensions::types::JsonSchema;
use serde_json::json;

use super::*;

const KEY: [u8; 3] = [0xa1, 0xb2, 0xc3];
const HEAD: u64 = 1024;

/// In-memory source, counts openings.
struct Memory {
    data: Bytes,
    opens: AtomicUsize,
}

#[async_trait]
impl SourceProvider for Memory {
    fn kind(&self) -> &str {
        "memory"
    }
    fn config_schema(&self) -> JsonSchema {
        JsonSchema::default()
    }
    async fn validate(&self, _spec: &SourceSpec) -> ExtResult<SourceInfo> {
        unimplemented!()
    }
    async fn open(&self, _src: &StoredSource, range: Option<ByteRange>) -> ExtResult<ByteStream> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        let len = self.data.len() as u64;
        let (start, end) = match range {
            None => (0, len.saturating_sub(1)),
            Some(r) => (r.start, r.end.unwrap_or(len - 1).min(len - 1)),
        };
        let chunk = if len == 0 {
            Bytes::new()
        } else {
            self.data.slice(start as usize..=end as usize)
        };
        // in small chunks, so that assembly is tested too
        let parts: Vec<_> = chunk
            .chunks(333)
            .map(|c| Ok(Bytes::copy_from_slice(c)))
            .collect();
        Ok(Box::pin(stream::iter(parts)))
    }
    fn ffmpeg_input(&self, _src: &StoredSource) -> ExtResult<FfmpegInput> {
        unimplemented!()
    }
    async fn health(&self, _src: &StoredSource) -> ExtResult<SourceHealth> {
        unimplemented!()
    }
}

fn original(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7 % 251) as u8).collect()
}

fn encode_xor(plain: &[u8]) -> Vec<u8> {
    let n = plain.len().min(HEAD as usize);
    let mut out = xor(&plain[..n], &KEY);
    out.extend_from_slice(&plain[n..]);
    out
}

fn encode_xor_padded(plain: &[u8]) -> Vec<u8> {
    let mut out = encode_padded(&plain[..HEAD as usize], &KEY);
    out.extend_from_slice(&plain[HEAD as usize..]);
    out
}

fn setup(
    stored_bytes: Vec<u8>,
    transform: Arc<dyn StreamTransform>,
) -> (TransformedSource, StoredSource, Arc<Memory>, Arc<HeadCache>) {
    let size = stored_bytes.len() as u64;
    let memory = Arc::new(Memory {
        data: Bytes::from(stored_bytes),
        opens: AtomicUsize::new(0),
    });
    let cache = Arc::new(HeadCache::new(8));
    let config = TransformConfig(json!({ "key": hex_key(), "length": HEAD }));
    let ts = TransformedSource::new(memory.clone(), transform, config, cache.clone());
    let src = StoredSource {
        media_file_id: Uuid::now_v7(),
        kind: "memory".into(),
        config: json!({}),
        size: Some(size),
        etag: None,
    };
    (ts, src, memory, cache)
}

fn hex_key() -> String {
    KEY.iter().map(|b| format!("{b:02x}")).collect()
}

async fn read(ts: &TransformedSource, src: &StoredSource, header: Option<&str>) -> Vec<u8> {
    let size = ts.plain_size(src).await.unwrap();
    let span = match parse_range(header, size) {
        RangeRequest::Full => None,
        RangeRequest::Partial(s) => Some(s),
        RangeRequest::Unsatisfiable => panic!("unsatisfiable {header:?}"),
    };
    collect(ts.open(src, span).await.unwrap()).await.unwrap()
}

const RANGES: &[Option<&str>] = &[
    None,
    Some("bytes=0-"),
    Some("bytes=10-20"),
    Some("bytes=1000-2000"),
    Some("bytes=1023-1024"),
    Some("bytes=5000-5999"),
    Some("bytes=-500"),
    Some("bytes=1000-"),
    Some("bytes=0-0"),
];

fn expected(plain: &[u8], header: Option<&str>) -> Vec<u8> {
    match parse_range(header, plain.len() as u64) {
        RangeRequest::Partial(s) => plain[s.start as usize..=s.end as usize].to_vec(),
        _ => plain.to_vec(),
    }
}

#[tokio::test]
async fn same_length_transform_matches_original() {
    let plain = original(10_000);
    let (ts, src, _, _) = setup(encode_xor(&plain), Arc::new(XorHeader));
    assert_eq!(ts.plain_size(&src).await.unwrap(), 10_000);
    for header in RANGES {
        assert_eq!(
            read(&ts, &src, *header).await,
            expected(&plain, *header),
            "{header:?}"
        );
    }
}

#[tokio::test]
async fn length_changing_transform_matches_original() {
    let plain = original(10_000);
    let stored = encode_xor_padded(&plain);
    assert_eq!(stored.len(), 10_016);
    let (ts, src, _, _) = setup(stored, Arc::new(XorHeaderPadded));
    assert_eq!(ts.plain_size(&src).await.unwrap(), 10_000);
    for header in RANGES {
        assert_eq!(
            read(&ts, &src, *header).await,
            expected(&plain, *header),
            "{header:?}"
        );
    }
}

#[tokio::test]
async fn decoded_head_is_cached() {
    let plain = original(10_000);
    let (ts, src, memory, cache) = setup(encode_xor(&plain), Arc::new(XorHeader));
    read(&ts, &src, Some("bytes=0-100")).await;
    let after_first = memory.opens.load(Ordering::SeqCst);
    assert_eq!(cache.len(), 1);
    // reading only from the header no longer opens the source
    read(&ts, &src, Some("bytes=200-300")).await;
    assert_eq!(memory.opens.load(Ordering::SeqCst), after_first);
    // another source version (ETag) is decoded again
    let changed = StoredSource {
        etag: Some("v2".into()),
        ..src.clone()
    };
    ts.head(&changed).await.unwrap();
    assert_eq!(cache.len(), 2);
}

#[tokio::test]
async fn short_and_empty_sources() {
    // shorter than the header: the whole file is decoded
    let plain = original(100);
    let (ts, src, _, _) = setup(encode_xor(&plain), Arc::new(XorHeader));
    assert_eq!(read(&ts, &src, None).await, plain);
    assert_eq!(read(&ts, &src, Some("bytes=-10")).await, plain[90..]);

    let (ts, src, _, _) = setup(Vec::new(), Arc::new(XorHeader));
    assert_eq!(ts.plain_size(&src).await.unwrap(), 0);
    assert!(
        collect(ts.open(&src, None).await.unwrap())
            .await
            .unwrap()
            .is_empty()
    );

    // a length-changing variant over a short file is an error
    let (ts, src, _, _) = setup(original(100), Arc::new(XorHeaderPadded));
    assert!(ts.plain_size(&src).await.is_err());
}

#[tokio::test]
async fn detection_reads_source_head() {
    let plain = original(5000);
    let (_, src, memory, _) = setup(encode_xor_padded(&plain), Arc::new(XorHeaderPadded));
    assert!(TransformedSource::detects(&XorHeaderPadded, memory.as_ref(), &src).await);
    let (_, src, memory, _) = setup(plain, Arc::new(XorHeaderPadded));
    assert!(!TransformedSource::detects(&XorHeaderPadded, memory.as_ref(), &src).await);
}
