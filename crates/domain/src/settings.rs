//! Settings registry (server specification 5.2.2). Every key has a type, default value, validation,
//! group, UI description and a `secret` flag. A new setting is added here, never to
//! the configuration file.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use kinovna_extensions::host::SettingsView;
use kinovna_extensions::settings::{SettingDef, SettingGroup, SettingType, ValidationError};
use serde_json::{Value, json};

pub mod keys {
    pub const SERVER_NAME: &str = "general.server_name";
    pub const PUBLIC_URL: &str = "general.public_url";
    pub const UI_LANGUAGE: &str = "general.ui_language";

    pub const TMDB_TOKEN: &str = "tmdb.token";
    pub const TMDB_LANGUAGE: &str = "tmdb.language";
    pub const TMDB_FALLBACK_LANGUAGE: &str = "tmdb.fallback_language";
    pub const IMAGES_AUTO_DOWNLOAD: &str = "images.auto_download";
    pub const IMAGES_WIDTHS: &str = "images.widths";

    pub const FFMPEG_PATH: &str = "media.ffmpeg_path";
    pub const FFPROBE_PATH: &str = "media.ffprobe_path";
    pub const MEDIAINFO_PATH: &str = "media.mediainfo_path";
    pub const ANALYSIS_TIMEOUT: &str = "media.analysis_timeout_seconds";
    pub const WATCH_STABLE_SECONDS: &str = "media.watch_stable_seconds";
    pub const AUTO_IDENTIFY: &str = "media.auto_identify";

    pub const HLS_SEGMENT_SECONDS: &str = "hls.segment_seconds";
    pub const HLS_IDLE_TIMEOUT: &str = "hls.session_idle_timeout_seconds";
    pub const HLS_MAX_SESSIONS: &str = "hls.max_sessions";
    pub const TRANSCODE_CODECS: &str = "transcode.audio_codecs";
    pub const TRANSCODE_SURROUND_BITRATE: &str = "transcode.surround_bitrate_kbps";
    pub const TRANSCODE_STEREO_BITRATE: &str = "transcode.stereo_bitrate_kbps";
    pub const SIGNED_URL_TTL: &str = "playback.signed_url_ttl_hours";
    pub const RESUME_MIN_PERCENT: &str = "playback.resume_min_percent";
    pub const WATCHED_PERCENT: &str = "playback.watched_percent";
    /// Videos an account may play at once; 0 = unlimited.
    pub const MAX_STREAMS_PER_USER: &str = "playback.max_streams_per_user";

    pub const DEFAULT_PROFILES: &str = "devices.default_profiles";

    pub const HTTP_ALLOW_PRIVATE: &str = "http_sources.allow_private_networks";
    pub const HTTP_CONNECT_TIMEOUT: &str = "http_sources.connect_timeout_seconds";
    pub const HTTP_MAX_REDIRECTS: &str = "http_sources.max_redirects";

    /// Days until a finished job is deleted.
    pub const JOBS_KEEP_DAYS: &str = "jobs.keep_days";
    /// Every title that no longer changes is refreshed once in this many days (1 = every night).
    pub const METADATA_REFRESH_DAYS: &str = "metadata.refresh_days";
    pub const JOBS_PROBE: &str = "jobs.concurrency.probe";
    pub const JOBS_FFMPEG: &str = "jobs.concurrency.ffmpeg";
    pub const JOBS_METADATA: &str = "jobs.concurrency.metadata";
    pub const JOBS_HEALTH_CRON: &str = "jobs.health_check_cron";
    pub const JOBS_SCAN_CRON: &str = "jobs.scan_cron";
    pub const JOBS_IDENTIFY_CRON: &str = "jobs.identify_cron";
    pub const JOBS_METADATA_REFRESH_CRON: &str = "jobs.metadata_refresh_cron";
    pub const JOBS_CLEANUP_CRON: &str = "jobs.cleanup_cron";

    pub const ACCESS_TOKEN_MINUTES: &str = "auth.access_token_minutes";
    pub const REFRESH_TOKEN_DAYS: &str = "auth.refresh_token_days";
    pub const PAIRING_CODE_MINUTES: &str = "auth.pairing_code_minutes";
    /// Days after access (subscription) expires during which the user can still play.
    pub const ACCESS_GRACE_DAYS: &str = "auth.access_grace_days";
    /// Page where the user extends access (e.g. the page of a payment plugin).
    pub const ACCESS_RENEW_LINK: &str = "auth.access_renew_link";
    /// Anyone can create an account on the sign-in page (invitation links work always).
    pub const REGISTRATION_OPEN: &str = "auth.registration_open";
    /// A self-registered account waits for an administrator's approval.
    pub const REGISTRATION_APPROVAL: &str = "auth.registration_approval";
    /// Role of a self-registered account.
    pub const REGISTRATION_ROLE: &str = "auth.registration_role";
    /// Access (trial) of a self-registered account in days; 0 = unrestricted.
    pub const REGISTRATION_ACCESS_DAYS: &str = "auth.registration_access_days";

    /// Library pages (`GET /items`) of one user per minute; 0 = unlimited.
    pub const API_LISTS_PER_MINUTE: &str = "api.list_pages_per_minute";
    /// API requests of one user per minute (without playback and images); 0 = unlimited.
    pub const API_REQUESTS_PER_MINUTE: &str = "api.requests_per_minute";

    pub const LOG_LEVEL: &str = "logging.level";

    pub const PLUGIN_CATALOGS: &str = "plugins.catalogs";
    pub const PLUGIN_AUTO_UPDATE: &str = "plugins.auto_update";
    pub const JOBS_PLUGIN_UPDATE_CRON: &str = "jobs.plugin_update_cron";
}

/// Official Kinovna plugin catalog (GitHub, the default in the `plugins.catalogs` setting).
pub const OFFICIAL_CATALOG: &str =
    "https://raw.githubusercontent.com/Kinovna/kinovna-plugins/main/index.json";

pub mod groups {
    pub const GENERAL: &str = "general";
    pub const METADATA: &str = "metadata";
    pub const MEDIA: &str = "media";
    pub const PLAYBACK: &str = "playback";
    pub const DEVICES: &str = "devices";
    pub const HTTP_SOURCES: &str = "http_sources";
    pub const JOBS: &str = "jobs";
    /// Schedules of scheduled jobs (edited by the jobs page, not the general settings).
    pub const TASKS: &str = "tasks";
    pub const SECURITY: &str = "security";
    pub const LOGGING: &str = "logging";
    pub const PLUGINS: &str = "plugins";
}

const fn group(
    id: &'static str,
    title: &'static str,
    description: &'static str,
    order: i32,
) -> SettingGroup {
    SettingGroup {
        id,
        title,
        description,
        order,
    }
}

fn core_groups() -> Vec<SettingGroup> {
    vec![
        group(
            groups::GENERAL,
            "General",
            "Server name, public URL and interface language.",
            10,
        ),
        group(
            groups::METADATA,
            "Metadata",
            "Downloading metadata and images from TMDB.",
            20,
        ),
        group(
            groups::MEDIA,
            "Media analysis",
            "Paths to ffmpeg, ffprobe and MediaInfo, and analysis limits.",
            30,
        ),
        group(
            groups::PLAYBACK,
            "Playback",
            "HLS sessions, audio transcoding and signed link validity.",
            40,
        ),
        group(
            groups::DEVICES,
            "Devices",
            "Default capability profiles of client platforms.",
            45,
        ),
        group(
            groups::HTTP_SOURCES,
            "HTTP sources",
            "Rules for sources added via a direct link.",
            50,
        ),
        group(groups::JOBS, "Jobs", "Background job concurrency.", 60),
        group(
            groups::TASKS,
            "Scheduled tasks",
            "Schedules of scheduled tasks (edited on the Scheduled tasks page).",
            65,
        ),
        group(
            groups::SECURITY,
            "Security",
            "Session and pairing code lifetimes, key rotation.",
            70,
        ),
        group(
            groups::LOGGING,
            "Logging",
            "Log level and recent entries.",
            80,
        ),
        group(
            groups::PLUGINS,
            "Plugins",
            "Plugin catalogs (like Terraform registries) offered on the Plugins page.",
            85,
        ),
    ]
}

fn def(
    key: &'static str,
    group: &'static str,
    title: &'static str,
    description: &'static str,
    ty: SettingType,
    default: Value,
) -> SettingDef {
    SettingDef {
        key,
        group,
        title,
        description,
        ty,
        default,
        secret: false,
        section: None,
        labels: &[],
        visible_if: None,
    }
}

fn int(min: i64, max: i64) -> SettingType {
    SettingType::Integer { min, max }
}

fn text(max_len: usize) -> SettingType {
    SettingType::String {
        min_len: 1,
        max_len,
    }
}

const LANGUAGES: &[&str] = &["cs-CZ", "en-US", "sk-SK", "de-DE"];
pub const IMAGE_WIDTHS: &[i64] = &[200, 400, 800, 1280, 1920];
const AUDIO_CODECS: &[&str] = &["eac3", "ac3", "aac"];

fn core_defs() -> Vec<SettingDef> {
    use groups as g;
    use keys as k;
    vec![
        def(
            k::SERVER_NAME,
            g::GENERAL,
            "Server name",
            "Shown in clients and during pairing.",
            text(64),
            json!("Kinovna"),
        ),
        def(
            k::PUBLIC_URL,
            g::GENERAL,
            "Public URL",
            "The URL at which clients reach the server (e.g. https://kino.example.cz). Used for generated links.",
            SettingType::Url { allow_empty: true },
            json!(""),
        ),
        def(
            k::UI_LANGUAGE,
            g::GENERAL,
            "Default interface language",
            "",
            SettingType::Enum(&["en", "cs", "sk"]),
            json!("en"),
        ),
        SettingDef {
            secret: true,
            section: None,
            labels: &[],
            ..def(
                k::TMDB_TOKEN,
                g::METADATA,
                "TMDB token",
                "API Read Access Token (v4) from your account settings on themoviedb.org.",
                SettingType::String {
                    min_len: 0,
                    max_len: 1024,
                },
                json!(""),
            )
        },
        def(
            k::TMDB_LANGUAGE,
            g::METADATA,
            "Metadata language",
            "",
            SettingType::Enum(LANGUAGES),
            json!("cs-CZ"),
        ),
        def(
            k::TMDB_FALLBACK_LANGUAGE,
            g::METADATA,
            "Fallback language",
            "Used when the title or overview is missing in the primary language.",
            SettingType::Enum(LANGUAGES),
            json!("en-US"),
        ),
        def(
            k::IMAGES_AUTO_DOWNLOAD,
            g::METADATA,
            "Download images automatically",
            "",
            SettingType::Bool,
            json!(true),
        ),
        def(
            k::IMAGES_WIDTHS,
            g::METADATA,
            "Thumbnail sizes",
            "Widths in pixels at which the server generates WebP thumbnails.",
            SettingType::IntegerSet(IMAGE_WIDTHS),
            json!(IMAGE_WIDTHS),
        ),
        def(
            k::FFMPEG_PATH,
            g::MEDIA,
            "ffmpeg path",
            "",
            text(1024),
            json!("ffmpeg"),
        ),
        def(
            k::FFPROBE_PATH,
            g::MEDIA,
            "ffprobe path",
            "",
            text(1024),
            json!("ffprobe"),
        ),
        def(
            k::MEDIAINFO_PATH,
            g::MEDIA,
            "MediaInfo path",
            "",
            text(1024),
            json!("mediainfo"),
        ),
        def(
            k::ANALYSIS_TIMEOUT,
            g::MEDIA,
            "Analysis timeout (s)",
            "Limit for a single ffprobe or MediaInfo run.",
            int(5, 600),
            json!(60),
        ),
        def(
            k::WATCH_STABLE_SECONDS,
            g::MEDIA,
            "Watcher: stable size (s)",
            "A new file found by the folder watcher is queued once its size has not changed for this long (copying finished).",
            int(1, 3600),
            json!(60),
        ),
        def(
            k::AUTO_IDENTIFY,
            g::MEDIA,
            "Add identified new titles automatically",
            "Scan and folder watcher add a new file without review when its name and year match exactly one movie or series on TMDB (series: the series folder, e.g. \"Dark (2017)\"). Files of titles already in the library are added either way.",
            SettingType::Bool,
            json!(true),
        ),
        def(
            k::HLS_SEGMENT_SECONDS,
            g::PLAYBACK,
            "HLS segment length (s)",
            "",
            int(2, 12),
            json!(6),
        ),
        def(
            k::HLS_IDLE_TIMEOUT,
            g::PLAYBACK,
            "End idle session after (s)",
            "",
            int(30, 3600),
            json!(120),
        ),
        def(
            k::HLS_MAX_SESSIONS,
            g::PLAYBACK,
            "Max. concurrent HLS sessions",
            "",
            int(1, 64),
            json!(4),
        ),
        def(
            k::TRANSCODE_CODECS,
            g::PLAYBACK,
            "Audio transcode target codecs",
            "In order of preference. The first codec the device supports is used.",
            SettingType::EnumList(AUDIO_CODECS),
            json!(AUDIO_CODECS),
        ),
        def(
            k::TRANSCODE_SURROUND_BITRATE,
            g::PLAYBACK,
            "Surround audio bitrate (kb/s)",
            "EAC3 and AC3, max. 5.1.",
            int(192, 1536),
            json!(640),
        ),
        def(
            k::TRANSCODE_STEREO_BITRATE,
            g::PLAYBACK,
            "Stereo audio bitrate (kb/s)",
            "AAC stereo.",
            int(96, 512),
            json!(256),
        ),
        def(
            k::MAX_STREAMS_PER_USER,
            g::PLAYBACK,
            "Videos at once per user",
            "How many videos one account with all its profiles may play at the same time, on different devices. 0 = unlimited. A different limit for one user is set in Users.",
            int(0, 100),
            json!(3),
        ),
        def(
            k::RESUME_MIN_PERCENT,
            g::PLAYBACK,
            "Continue watching from (%)",
            "How much of a movie or episode has to be played before it shows up in Continue watching (also for positions synced from other services). 0 = any started title.",
            int(0, 10),
            json!(crate::watch::RESUME_MIN_PERCENT),
        ),
        def(
            k::WATCHED_PERCENT,
            g::PLAYBACK,
            "Watched at (%)",
            "Share of a movie or episode after which stopping marks it as watched (it leaves Continue watching). Known end credits take precedence, and less than 1 min (episode) / 3 min (movie) left always counts as watched.",
            int(50, 100),
            json!(crate::watch::WATCHED_PERCENT),
        ),
        def(
            k::SIGNED_URL_TTL,
            g::PLAYBACK,
            "Signed link validity (h)",
            "",
            int(1, 168),
            json!(12),
        ),
        def(
            k::DEFAULT_PROFILES,
            g::DEVICES,
            "Platform profile overrides",
            "JSON object { \"<platform>\": <capability profile> }. Replaces the built-in default profile of a platform; a profile stored on a device still takes precedence.",
            SettingType::ValidatedJson(crate::profiles::validate_overrides),
            json!({}),
        ),
        def(
            k::PLUGIN_CATALOGS,
            g::PLUGINS,
            "Plugin catalogs",
            "JSON object { \"<name>\": \"<URL of index.json>\" }. Plugins from these catalogs can be installed and updated on the Plugins page.",
            SettingType::ValidatedJson(validate_catalogs),
            json!({ "Kinovna": OFFICIAL_CATALOG }),
        ),
        def(
            k::PLUGIN_AUTO_UPDATE,
            g::PLUGINS,
            "Update plugins automatically",
            "The \"Update plugins\" task installs newer versions from the catalogs. A version asking for new permissions is never installed automatically. Each plugin can opt out on the Plugins page.",
            SettingType::Bool,
            json!(true),
        ),
        def(
            k::HTTP_ALLOW_PRIVATE,
            g::HTTP_SOURCES,
            "Allow private networks",
            "Allows HTTP sources on localhost and in private ranges (SSRF protection is then disabled).",
            SettingType::Bool,
            json!(false),
        ),
        def(
            k::HTTP_CONNECT_TIMEOUT,
            g::HTTP_SOURCES,
            "Connection timeout (s)",
            "",
            int(1, 120),
            json!(10),
        ),
        def(
            k::HTTP_MAX_REDIRECTS,
            g::HTTP_SOURCES,
            "Max. redirects",
            "",
            int(0, 20),
            json!(5),
        ),
        def(
            k::METADATA_REFRESH_DAYS,
            g::METADATA,
            "Refresh older titles once in (days)",
            "New and airing titles are refreshed every night, the others are spread over this many nights. 1 = everything every night.",
            int(1, 90),
            json!(7),
        ),
        def(
            k::JOBS_KEEP_DAYS,
            g::JOBS,
            "Keep finished jobs (days)",
            "Records of finished background jobs older than this are deleted. Failed ones are kept for 90 days.",
            int(1, 365),
            json!(7),
        ),
        def(
            k::JOBS_PROBE,
            g::JOBS,
            "Analysis concurrency",
            "Number of ffprobe/MediaInfo jobs running at once.",
            int(1, 16),
            json!(2),
        ),
        def(
            k::JOBS_FFMPEG,
            g::JOBS,
            "ffmpeg job concurrency",
            "Generating audio tracks, etc.",
            int(1, 8),
            json!(1),
        ),
        def(
            k::JOBS_METADATA,
            g::JOBS,
            "Metadata concurrency",
            "Downloading metadata and images.",
            int(1, 16),
            json!(4),
        ),
        def(
            k::JOBS_HEALTH_CRON,
            g::TASKS,
            "Media file check schedule",
            "Cron expression (s m h day month weekday). Empty = manual only.",
            SettingType::Cron,
            json!("0 30 4 * * *"),
        ),
        def(
            k::JOBS_METADATA_REFRESH_CRON,
            g::TASKS,
            "Metadata refresh schedule",
            "Cron expression. Refreshes TMDB titles that are not locked (new seasons and episodes, translations). Empty = manual only.",
            SettingType::Cron,
            json!("0 0 4 * * *"),
        ),
        def(
            k::JOBS_CLEANUP_CRON,
            g::TASKS,
            "Cleanup schedule",
            "Cron expression. Removes old finished jobs, task history and leftover conversion files. Empty = manual only.",
            SettingType::Cron,
            json!("0 0 3 * * *"),
        ),
        def(
            k::JOBS_PLUGIN_UPDATE_CRON,
            g::TASKS,
            "Plugin update schedule",
            "Cron expression. Installs newer plugin versions from the catalogs. Empty = manual only.",
            SettingType::Cron,
            json!("0 30 4 * * *"),
        ),
        def(
            k::JOBS_SCAN_CRON,
            g::TASKS,
            "Optional scan schedule",
            "Cron expression. Empty = manual only. The scan adds clear files (episodes and versions of titles already in the library, titles identified on TMDB) right away; everything else waits in Found files.",
            SettingType::Cron,
            json!(""),
        ),
        def(
            k::JOBS_IDENTIFY_CRON,
            g::TASKS,
            "Identify found files schedule",
            "Cron expression. Goes through Found files without scanning the disks: clear files (TMDB, then other metadata sources) are added to the library, the rest gets a suggestion. Empty = manual only.",
            SettingType::Cron,
            json!("0 0 6 * * *"),
        ),
        def(
            k::API_LISTS_PER_MINUTE,
            g::SECURITY,
            "Library pages per user (per minute)",
            "Apps that download the whole library over and over are slowed down to this rate, half of it passes at once. 0 = unlimited. A different limit for one user is set in Users.",
            int(0, 6000),
            json!(60),
        ),
        def(
            k::API_REQUESTS_PER_MINUTE,
            g::SECURITY,
            "API requests per user (per minute)",
            "All requests except playback, images, sign-in and uploads. Requests over the limit wait for their turn. 0 = unlimited.",
            int(0, 60000),
            json!(180),
        ),
        def(
            k::ACCESS_TOKEN_MINUTES,
            g::SECURITY,
            "Access token lifetime (min)",
            "",
            int(5, 120),
            json!(15),
        ),
        def(
            k::REFRESH_TOKEN_DAYS,
            g::SECURITY,
            "Session lifetime (days)",
            "Refresh token lifetime.",
            int(1, 365),
            json!(90),
        ),
        def(
            k::PAIRING_CODE_MINUTES,
            g::SECURITY,
            "Pairing code lifetime (min)",
            "",
            int(1, 60),
            json!(10),
        ),
        def(
            k::ACCESS_GRACE_DAYS,
            g::SECURITY,
            "Access grace period (days)",
            "How many days after the access date (subscription) a user can still play. Users without an access date are not limited.",
            int(0, 60),
            json!(0),
        ),
        def(
            k::ACCESS_RENEW_LINK,
            g::SECURITY,
            "Access renewal page",
            "Internal path shown to users whose access expired, e.g. the page of a payment plugin (/plugins/fio/pay). Empty = no link.",
            SettingType::String {
                min_len: 0,
                max_len: 200,
            },
            json!(""),
        ),
        def(
            k::REGISTRATION_OPEN,
            g::SECURITY,
            "Open registration",
            "Anyone who can reach the server can create an account on the sign-in page. Invitation links from user management work even when this is off.",
            SettingType::Bool,
            json!(false),
        ),
        def(
            k::REGISTRATION_APPROVAL,
            g::SECURITY,
            "Approve new accounts",
            "A self-registered account stays blocked until an administrator approves it in user management. Administrators get a notification.",
            SettingType::Bool,
            json!(true),
        ),
        def(
            k::REGISTRATION_ROLE,
            g::SECURITY,
            "Role of new accounts",
            "Role key of self-registered accounts (user or a custom role). The administrator role is never given; an unknown role falls back to user.",
            SettingType::String {
                min_len: 1,
                max_len: 64,
            },
            json!("user"),
        ),
        def(
            k::REGISTRATION_ACCESS_DAYS,
            g::SECURITY,
            "Access of new accounts (days)",
            "Trial access of a self-registered account; after it the user cannot play until access is extended. 0 = unrestricted.",
            int(0, 3650),
            json!(0),
        ),
        def(
            k::LOG_LEVEL,
            g::LOGGING,
            "Log level",
            "Filter in tracing format, e.g. info or info,kinovna=debug.",
            SettingType::LogFilter,
            json!("info"),
        ),
    ]
}

/// All known groups and keys (core + extensions).
#[derive(Debug)]
pub struct SettingsRegistry {
    groups: Vec<SettingGroup>,
    defs: Vec<SettingDef>,
    index: HashMap<&'static str, usize>,
}

impl SettingsRegistry {
    /// Core registry extended with extension settings.
    pub fn new(extension_settings: &[(SettingGroup, Vec<SettingDef>)]) -> Self {
        let mut groups = core_groups();
        let mut defs = core_defs();
        for (group, ext_defs) in extension_settings {
            // an extension may add keys to an existing group too (job schedules in the `tasks` group)
            if !groups.iter().any(|g| g.id == group.id) {
                groups.push(group.clone());
            }
            defs.extend(ext_defs.iter().cloned());
        }
        groups.sort_by_key(|g| g.order);
        let mut index = HashMap::with_capacity(defs.len());
        for (i, d) in defs.iter().enumerate() {
            assert!(
                index.insert(d.key, i).is_none(),
                "duplicate setting key {}",
                d.key
            );
            assert!(
                groups.iter().any(|g| g.id == d.group),
                "unknown group {} for {}",
                d.group,
                d.key
            );
        }
        Self {
            groups,
            defs,
            index,
        }
    }

    pub fn groups(&self) -> &[SettingGroup] {
        &self.groups
    }

    pub fn group(&self, id: &str) -> Option<&SettingGroup> {
        self.groups.iter().find(|g| g.id == id)
    }

    pub fn defs(&self) -> &[SettingDef] {
        &self.defs
    }

    pub fn defs_in<'a>(&'a self, group: &'a str) -> impl Iterator<Item = &'a SettingDef> {
        self.defs.iter().filter(move |d| d.group == group)
    }

    pub fn get(&self, key: &str) -> Option<&SettingDef> {
        self.index.get(key).map(|&i| &self.defs[i])
    }

    /// Validates the value of a known key.
    pub fn validate(&self, key: &str, value: &Value) -> Result<Value, ValidationError> {
        let def = self.get(key).ok_or_else(|| ValidationError {
            key: key.to_owned(),
            message: "unknown setting".to_owned(),
        })?;
        def.validate(value)
    }
}

/// Immutable snapshot of values (secret values decrypted). A missing key = the default value.
#[derive(Debug, Clone)]
pub struct Snapshot {
    registry: Arc<SettingsRegistry>,
    /// Only values stored in the DB (override defaults).
    stored: BTreeMap<String, Value>,
}

impl Snapshot {
    pub fn new(registry: Arc<SettingsRegistry>, stored: BTreeMap<String, Value>) -> Self {
        Self { registry, stored }
    }

    pub fn registry(&self) -> &Arc<SettingsRegistry> {
        &self.registry
    }

    pub fn stored(&self) -> &BTreeMap<String, Value> {
        &self.stored
    }

    pub fn is_stored(&self, key: &str) -> bool {
        self.stored.contains_key(key)
    }

    /// Copy with overridden values (to verify unsaved changes).
    pub fn with_overrides(&self, overrides: BTreeMap<String, Value>) -> Self {
        let mut stored = self.stored.clone();
        stored.extend(overrides);
        Self {
            registry: Arc::clone(&self.registry),
            stored,
        }
    }

    pub fn value(&self, key: &str) -> Value {
        self.stored
            .get(key)
            .cloned()
            .or_else(|| self.registry.get(key).map(|d| d.default.clone()))
            .unwrap_or(Value::Null)
    }

    pub fn str(&self, key: &str) -> String {
        self.value(key).as_str().unwrap_or_default().to_owned()
    }

    pub fn int(&self, key: &str) -> i64 {
        self.value(key).as_i64().unwrap_or_default()
    }

    pub fn bool(&self, key: &str) -> bool {
        self.value(key).as_bool().unwrap_or_default()
    }
}

/// Plugin catalogs: `{ "name": "http(s)://…/index.json" }`.
fn validate_catalogs(value: &Value) -> Result<(), String> {
    for (name, url) in value.as_object().into_iter().flatten() {
        let url = url
            .as_str()
            .ok_or_else(|| format!("{name}: URL must be a string"))?;
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            return Err(format!("{name}: use an http(s) URL"));
        }
    }
    Ok(())
}

impl SettingsView for Snapshot {
    fn get(&self, key: &str) -> Option<Value> {
        self.registry.get(key)?;
        Some(self.value(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid() {
        let registry = SettingsRegistry::new(&[]);
        for def in registry.defs() {
            let normalized = def.validate(&def.default).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(
                normalized, def.default,
                "default of {} is not normalized",
                def.key
            );
        }
    }

    #[test]
    fn every_group_has_settings() {
        let registry = SettingsRegistry::new(&[]);
        for group in registry.groups() {
            assert!(
                registry.defs_in(group.id).next().is_some(),
                "empty group {}",
                group.id
            );
        }
    }

    #[test]
    fn snapshot_falls_back_to_default() {
        let registry = Arc::new(SettingsRegistry::new(&[]));
        let mut stored = BTreeMap::new();
        stored.insert(keys::HLS_SEGMENT_SECONDS.to_owned(), json!(4));
        let snap = Snapshot::new(registry, stored);
        assert_eq!(snap.int(keys::HLS_SEGMENT_SECONDS), 4);
        assert_eq!(snap.int(keys::HLS_MAX_SESSIONS), 4);
        assert_eq!(snap.str(keys::TMDB_LANGUAGE), "cs-CZ");
        assert_eq!(SettingsView::get(&snap, "neexistuje"), None);
        let overridden = snap.with_overrides(BTreeMap::from([(
            keys::HLS_MAX_SESSIONS.to_owned(),
            json!(9),
        )]));
        assert_eq!(overridden.int(keys::HLS_MAX_SESSIONS), 9);
    }

    #[test]
    fn extension_settings_are_merged() {
        let group = SettingGroup {
            id: "plugin.csfd",
            title: "ČSFD",
            description: "",
            order: 100,
        };
        let defs = vec![SettingDef {
            key: "plugin.csfd.enabled",
            group: "plugin.csfd",
            title: "Zapnuto",
            description: "",
            ty: SettingType::Bool,
            default: json!(false),
            secret: false,
            section: None,
            labels: &[],
            visible_if: None,
        }];
        let registry = SettingsRegistry::new(&[(group, defs)]);
        assert!(registry.get("plugin.csfd.enabled").is_some());
        assert_eq!(registry.groups().last().unwrap().id, "plugin.csfd");
    }
}
