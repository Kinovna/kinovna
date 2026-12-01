//! Internal source endpoint (server specification 5.24): a registry of sources that the tools
//! (ffprobe, MediaInfo, ffmpeg) read through loopback instead of directly.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use kinovna_domain::signing::{self, Signature, SignatureError};
use kinovna_media::source::ResolvedSource;
use time::OffsetDateTime;
use uuid::Uuid;

/// Validity of the internal URL signature (renewed on every tool start).
pub const SIGNATURE_TTL_SECONDS: i64 = 5 * 60;

pub fn source_path(id: Uuid) -> String {
    format!("/internal/source/{id}")
}

#[derive(Default)]
struct Entries(HashMap<Uuid, Arc<ResolvedSource>>);

pub struct InternalSources {
    addr: SocketAddr,
    entries: Arc<Mutex<Entries>>,
}

/// The registration is valid while it lives (RAII).
pub struct Registration {
    pub id: Uuid,
    entries: Arc<Mutex<Entries>>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.entries
            .lock()
            .expect("internal sources lock")
            .0
            .remove(&self.id);
    }
}

impl InternalSources {
    pub fn new(addr: SocketAddr) -> Self {
        Self {
            addr,
            entries: Arc::default(),
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Exposes the source to the tools under a random ID.
    pub fn register(&self, source: Arc<ResolvedSource>) -> Registration {
        let id = Uuid::new_v4();
        self.entries
            .lock()
            .expect("internal sources lock")
            .0
            .insert(id, source);
        Registration {
            id,
            entries: Arc::clone(&self.entries),
        }
    }

    pub fn get(&self, id: Uuid) -> Option<Arc<ResolvedSource>> {
        self.entries
            .lock()
            .expect("internal sources lock")
            .0
            .get(&id)
            .cloned()
    }

    /// Signed URL with a short validity.
    pub fn url(&self, id: Uuid, hmac_key: &[u8]) -> String {
        self.url_with_ttl(id, hmac_key, SIGNATURE_TTL_SECONDS)
    }

    /// Signed URL for long-running tools (HLS: ffmpeg reads the source for the whole session).
    pub fn url_with_ttl(&self, id: Uuid, hmac_key: &[u8], ttl_seconds: i64) -> String {
        let exp = OffsetDateTime::now_utc().unix_timestamp() + ttl_seconds;
        let path = source_path(id);
        let sig = signing::sign(hmac_key, &path, Uuid::nil(), exp);
        format!("http://{}{path}?{}", self.addr, sig.query())
    }
}

pub fn verify(hmac_key: &[u8], id: Uuid, signature: &Signature) -> Result<(), SignatureError> {
    if signature.uid != Uuid::nil() {
        return Err(SignatureError::Invalid);
    }
    signing::verify(
        hmac_key,
        &source_path(id),
        signature,
        OffsetDateTime::now_utc().unix_timestamp(),
    )
}
