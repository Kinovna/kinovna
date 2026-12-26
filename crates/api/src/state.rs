use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use kinovna_domain::settings::{Snapshot, keys};
use kinovna_extensions::ExtensionRegistry;
use sqlx::MySqlPool;

use kinovna_media::transformed::HeadCache;

use crate::services::events::EventBus;
use crate::services::hls::HlsSessions;
use crate::services::internal::InternalSources;
use crate::services::plugins::Plugins;
use crate::services::previews::PreviewCache;
use crate::services::scan::Scans;
use crate::services::secrets::SecretsManager;
use crate::services::settings::SettingsService;
use crate::services::tasks::Tasks;
use crate::services::telemetry::Telemetry;
use crate::services::watch::ProgressThrottle;
use crate::services::watcher::Watchers;

/// Bootstrap values the API needs.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub data_dir: PathBuf,
    pub media_base: PathBuf,
    /// Address of the internal source endpoint (loopback only).
    pub internal_addr: SocketAddr,
}

/// Paths to external tools from the current settings.
#[derive(Debug, Clone)]
pub struct ToolPaths {
    pub ffmpeg: String,
    pub ffprobe: String,
    pub mediainfo: String,
}

impl ToolPaths {
    pub fn from_settings(s: &Snapshot) -> Self {
        Self {
            ffmpeg: s.str(keys::FFMPEG_PATH),
            ffprobe: s.str(keys::FFPROBE_PATH),
            mediainfo: s.str(keys::MEDIAINFO_PATH),
        }
    }
}

pub struct StateParts {
    pub db: MySqlPool,
    pub config: CoreConfig,
    pub settings: Arc<SettingsService>,
    pub secrets: Arc<SecretsManager>,
    pub extensions: Arc<ExtensionRegistry>,
    pub telemetry: Arc<Telemetry>,
}

#[derive(Clone)]
pub struct AppState {
    inner: Arc<Inner>,
}

struct Inner {
    parts: StateParts,
    events: EventBus,
    http: reqwest::Client,
    internal: InternalSources,
    head_cache: Arc<HeadCache>,
    previews: PreviewCache,
    links: crate::services::links::LinkCache,
    scans: Scans,
    tasks: Tasks,
    watch_throttle: ProgressThrottle,
    hls: HlsSessions,
    watchers: Watchers,
    plugins: Plugins,
    roles: crate::services::roles::RoleCache,
    rate_limits: crate::services::rate_limit::RateLimits,
    active_streams: crate::services::stream_limit::ActiveStreams,
    uploads: crate::services::uploads::Uploads,
    client_releases: crate::services::client_releases::ClientReleases,
}

/// Number of decoded headers of transformed sources in memory.
const HEAD_CACHE_ENTRIES: usize = 256;

impl AppState {
    pub fn new(parts: StateParts) -> Self {
        let events = EventBus::new(Arc::clone(&parts.extensions));
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("Kinovna/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest client");
        Self {
            inner: Arc::new(Inner {
                internal: InternalSources::new(parts.config.internal_addr),
                head_cache: Arc::new(HeadCache::new(HEAD_CACHE_ENTRIES)),
                previews: PreviewCache::default(),
                links: Default::default(),
                scans: Scans::default(),
                tasks: Tasks::default(),
                watch_throttle: ProgressThrottle::default(),
                hls: HlsSessions::new(&parts.config.data_dir),
                watchers: Watchers::default(),
                plugins: Plugins::default(),
                roles: Default::default(),
                rate_limits: Default::default(),
                active_streams: Default::default(),
                uploads: Default::default(),
                client_releases: Default::default(),
                parts,
                events,
                http,
            }),
        }
    }

    pub fn db(&self) -> &MySqlPool {
        &self.inner.parts.db
    }

    pub fn config(&self) -> &CoreConfig {
        &self.inner.parts.config
    }

    pub fn settings(&self) -> &Arc<SettingsService> {
        &self.inner.parts.settings
    }

    pub fn secrets(&self) -> &Arc<SecretsManager> {
        &self.inner.parts.secrets
    }

    pub fn extensions(&self) -> &Arc<ExtensionRegistry> {
        &self.inner.parts.extensions
    }

    pub fn telemetry(&self) -> &Arc<Telemetry> {
        &self.inner.parts.telemetry
    }

    pub fn events(&self) -> &EventBus {
        &self.inner.events
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.inner.http
    }

    pub fn internal(&self) -> &InternalSources {
        &self.inner.internal
    }

    pub fn previews(&self) -> &PreviewCache {
        &self.inner.previews
    }

    /// Direct links of sources from services while valid.
    pub fn links(&self) -> &crate::services::links::LinkCache {
        &self.inner.links
    }

    pub fn hls(&self) -> &HlsSessions {
        &self.inner.hls
    }

    pub fn watch_throttle(&self) -> &ProgressThrottle {
        &self.inner.watch_throttle
    }

    pub fn tasks(&self) -> &Tasks {
        &self.inner.tasks
    }

    pub fn plugins(&self) -> &Plugins {
        &self.inner.plugins
    }

    /// Open file uploads into storage.
    pub fn uploads(&self) -> &crate::services::uploads::Uploads {
        &self.inner.uploads
    }

    /// Latest releases of the client apps.
    pub fn client_releases(&self) -> &crate::services::client_releases::ClientReleases {
        &self.inner.client_releases
    }

    pub fn roles(&self) -> &crate::services::roles::RoleCache {
        &self.inner.roles
    }

    pub fn rate_limits(&self) -> &crate::services::rate_limit::RateLimits {
        &self.inner.rate_limits
    }

    pub fn active_streams(&self) -> &crate::services::stream_limit::ActiveStreams {
        &self.inner.active_streams
    }

    pub fn watchers(&self) -> &Watchers {
        &self.inner.watchers
    }

    pub fn scans(&self) -> &Scans {
        &self.inner.scans
    }

    pub fn head_cache(&self) -> &Arc<HeadCache> {
        &self.inner.head_cache
    }

    pub fn tools(&self) -> ToolPaths {
        ToolPaths::from_settings(&self.settings().snapshot())
    }
}
