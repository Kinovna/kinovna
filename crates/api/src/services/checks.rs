//! Verification of settings groups (`POST /admin/settings/test/{group}`, first-run wizard).

use kinovna_domain::settings::{Snapshot, groups, keys};
use kinovna_extensions::with_timeout;
use kinovna_media::tools::{self, ToolKind};
use serde::Serialize;
use utoipa::ToSchema;

use crate::error::{AppError, AppResult};
use crate::state::{AppState, ToolPaths};

const CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

#[derive(Debug, Serialize, ToSchema)]
pub struct CheckItem {
    pub name: String,
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CheckReport {
    pub ok: bool,
    pub items: Vec<CheckItem>,
}

impl CheckReport {
    pub fn from_items(items: Vec<CheckItem>) -> Self {
        Self {
            ok: items.iter().all(|i| i.ok),
            items,
        }
    }
}

fn item(name: &str, result: Result<String, String>) -> CheckItem {
    match result {
        Ok(message) => CheckItem {
            name: name.to_owned(),
            ok: true,
            message,
        },
        Err(message) => CheckItem {
            name: name.to_owned(),
            ok: false,
            message,
        },
    }
}

/// Groups that have a test.
pub const TESTABLE_GROUPS: &[&str] = &[groups::GENERAL, groups::METADATA, groups::MEDIA];

pub async fn run(state: &AppState, group: &str, settings: &Snapshot) -> AppResult<CheckReport> {
    let items = match group {
        groups::GENERAL => vec![check_public_url(state, settings).await],
        groups::METADATA => check_metadata(state, settings).await,
        groups::MEDIA => check_tools(&ToolPaths::from_settings(settings)).await,
        _ => return Err(AppError::NotFound),
    };
    Ok(CheckReport::from_items(items))
}

async fn check_public_url(state: &AppState, settings: &Snapshot) -> CheckItem {
    let url = settings.str(keys::PUBLIC_URL);
    if url.is_empty() {
        return item("public_url", Err("The public URL is not set.".into()));
    }
    let result = match state.http().get(format!("{url}/health")).send().await {
        Ok(res) if res.status().is_success() => Ok(format!("{url} is responding.")),
        Ok(res) => Err(format!(
            "{url}/health returned HTTP {}.",
            res.status().as_u16()
        )),
        Err(err) if err.is_timeout() => Err(format!("{url} did not respond in time.")),
        Err(_) => Err(format!("{url} is unreachable.")),
    };
    item("public_url", result)
}

async fn check_metadata(state: &AppState, settings: &Snapshot) -> Vec<CheckItem> {
    let mut items = Vec::new();
    for provider in state.extensions().metadata_providers() {
        let result = with_timeout(CHECK_TIMEOUT, provider.check(settings))
            .await
            .map_err(|e| e.to_string());
        items.push(item(provider.id(), result));
    }
    items
}

pub async fn check_tools(paths: &ToolPaths) -> Vec<CheckItem> {
    let (ffmpeg, ffprobe, mediainfo) = tokio::join!(
        tools::version(ToolKind::Ffmpeg, &paths.ffmpeg),
        tools::version(ToolKind::Ffprobe, &paths.ffprobe),
        tools::version(ToolKind::MediaInfo, &paths.mediainfo),
    );
    let version = |r: Result<String, tools::ToolError>| {
        r.map(|v| format!("verze {v}")).map_err(|e| e.to_string())
    };
    vec![
        item("ffmpeg", version(ffmpeg)),
        item("ffprobe", version(ffprobe)),
        item("mediainfo", version(mediainfo)),
    ]
}
