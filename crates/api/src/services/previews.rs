//! Source analysis results awaiting confirmation (`preview_id`, TTL 30 min, server specification 5.5.2),
//! so that ffprobe does not have to run again on `commit`. Kept in memory only.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kinovna_extensions::source::SourceInfo;
use kinovna_media::source::ResolvedSource;
use serde_json::Value;
use uuid::Uuid;

use crate::services::analysis::ProbeResult;

pub const TTL: Duration = Duration::from_secs(30 * 60);
const MAX_ENTRIES: usize = 2000;

/// Where the source comes from (for saving into `media_files`).
#[derive(Clone)]
pub enum Origin {
    Local {
        root_id: Uuid,
        rel_path: String,
    },
    Http {
        url: String,
        headers: std::collections::BTreeMap<String, String>,
        delivery_mode: String,
    },
    /// A file from a service (plugin source): the link in the service is stored, the direct link is resolved
    /// on every use.
    Link {
        source: String,
        link: kinovna_extensions::links::ResolvedLink,
        delivery_mode: String,
    },
}

pub struct Preview {
    pub id: Uuid,
    /// Item the analysis ran on (commit must go to the same item).
    pub item_id: Uuid,
    pub origin: Origin,
    pub source: Arc<ResolvedSource>,
    pub info: SourceInfo,
    pub transform_id: Option<String>,
    pub rule_id: Option<Uuid>,
    pub manual_config: Option<Value>,
    pub probe: ProbeResult,
    pub quick_hash: Option<[u8; 8]>,
    pub plain_size: Option<u64>,
}

#[derive(Default)]
pub struct PreviewCache {
    entries: Mutex<HashMap<Uuid, (Instant, Arc<Preview>)>>,
}

impl PreviewCache {
    pub fn insert(&self, preview: Preview) -> Arc<Preview> {
        let preview = Arc::new(preview);
        let mut entries = self.entries.lock().expect("preview cache lock");
        let now = Instant::now();
        entries.retain(|_, (created, _)| now.duration_since(*created) < TTL);
        if entries.len() >= MAX_ENTRIES
            && let Some(oldest) = entries
                .iter()
                .min_by_key(|(_, (c, _))| *c)
                .map(|(id, _)| *id)
        {
            entries.remove(&oldest);
        }
        entries.insert(preview.id, (now, Arc::clone(&preview)));
        preview
    }

    pub fn get(&self, id: Uuid) -> Option<Arc<Preview>> {
        let entries = self.entries.lock().expect("preview cache lock");
        entries
            .get(&id)
            .filter(|(created, _)| created.elapsed() < TTL)
            .map(|(_, p)| Arc::clone(p))
    }

    pub fn remove(&self, id: Uuid) {
        self.entries.lock().expect("preview cache lock").remove(&id);
    }
}
