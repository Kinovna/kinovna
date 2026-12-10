//! Latest releases of the client apps from GitHub (a public repo with packages). The server asks
//! at most once an hour and keeps the result in memory, so clients do not each ask GitHub
//! separately (public API limit) and a GitHub outage breaks nothing.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::dto::Platform;
use crate::state::AppState;

/// Public repo with installation packages (the "Klienti" workflow copies every release into it).
pub const RELEASES_REPO: &str = "Kinovna/kinovna-releases";
/// How long a fetched release is valid.
const TTL: Duration = Duration::from_secs(60 * 60);
/// After an error, GitHub is retried no sooner than this period.
const RETRY: Duration = Duration::from_secs(5 * 60);

/// Release package for one platform.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ClientAsset {
    pub platform: Platform,
    pub name: String,
    pub size: u64,
    pub url: String,
}

/// Latest client release.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ClientRelease {
    /// Version without `v` (e.g. `0.1.16`).
    #[schema(example = "0.1.16")]
    pub version: String,
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub published_at: Option<OffsetDateTime>,
    /// Release page on GitHub.
    pub page_url: String,
    /// Packages by platform (a platform may have several files, e.g. Linux AppImage and deb).
    pub assets: Vec<ClientAsset>,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default, with = "time::serde::rfc3339::option")]
    published_at: Option<OffsetDateTime>,
    html_url: String,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

/// Package platform by file name from the "Klienti" workflow.
fn asset_platform(name: &str) -> Option<Platform> {
    let n = name.to_ascii_lowercase();
    Some(
        if n.starts_with("kinovna-androidtv-") && n.ends_with(".apk") {
            Platform::Androidtv
        } else if n.starts_with("kinovna-android-") && n.ends_with(".apk") {
            Platform::Android
        } else if n.contains("-windows-") && n.ends_with(".exe") {
            Platform::Windows
        } else if n.contains("-macos-") && n.ends_with(".dmg") {
            Platform::Macos
        } else if n.contains("-linux-") && (n.ends_with(".appimage") || n.ends_with(".deb")) {
            Platform::Linux
        } else if n.starts_with("kinovna-webos-") && n.ends_with(".ipk") {
            Platform::Webos
        } else if n.starts_with("kinovna-tizen-") && n.ends_with(".wgt") {
            Platform::Tizen
        } else if n.starts_with("kinovna-tvos-") && n.ends_with(".ipa") {
            Platform::Tvos
        } else if n.starts_with("kinovna-ios-") && n.ends_with(".ipa") {
            Platform::Ios
        } else {
            return None;
        },
    )
}

/// Whether the file belongs to exactly this version (`-0.1.28.apk`, `-0.1.28-windows-...`, not `-0.1.2` or `-dev-abc`).
fn is_version_asset(name: &str, version: &str) -> bool {
    let tag = format!("-{version}");
    name.match_indices(&tag).any(|(i, _)| {
        let rest = &name[i + tag.len()..];
        rest.starts_with('-')
            || rest
                .strip_prefix('.')
                .is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_digit()))
    })
}

impl From<GithubRelease> for ClientRelease {
    fn from(r: GithubRelease) -> Self {
        let version = r.tag_name.trim_start_matches('v').to_owned();
        Self {
            version: version.clone(),
            published_at: r.published_at,
            page_url: r.html_url,
            assets: r
                .assets
                .into_iter()
                .filter(|a| is_version_asset(&a.name, &version))
                .filter_map(|a| {
                    Some(ClientAsset {
                        platform: asset_platform(&a.name)?,
                        name: a.name,
                        size: a.size,
                        url: a.browser_download_url,
                    })
                })
                .collect(),
        }
    }
}

/// Cache of the latest release: the moment until which it is valid, and the result (`None` = GitHub returned nothing).
#[derive(Default)]
pub struct ClientReleases(Mutex<Option<(Instant, Option<ClientRelease>)>>);

impl ClientReleases {
    fn cached(&self) -> Option<Option<ClientRelease>> {
        let guard = self.0.lock().expect("client releases");
        guard
            .as_ref()
            .filter(|(until, _)| *until > Instant::now())
            .map(|(_, release)| release.clone())
    }

    fn store(&self, ttl: Duration, release: Option<ClientRelease>) {
        *self.0.lock().expect("client releases") = Some((Instant::now() + ttl, release));
    }

    /// Last successfully fetched release (even an expired one) when GitHub is currently unavailable.
    fn stale(&self) -> Option<ClientRelease> {
        self.0
            .lock()
            .expect("client releases")
            .as_ref()
            .and_then(|(_, release)| release.clone())
    }
}

async fn fetch(state: &AppState) -> reqwest::Result<ClientRelease> {
    let release: GithubRelease = state
        .http()
        .get(format!(
            "https://api.github.com/repos/{RELEASES_REPO}/releases/latest"
        ))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(release.into())
}

/// Latest client release (from the cache, otherwise from GitHub).
pub async fn latest(state: &AppState) -> Option<ClientRelease> {
    let cache = state.client_releases();
    if let Some(release) = cache.cached() {
        return release;
    }
    match fetch(state).await {
        Ok(release) => {
            cache.store(TTL, Some(release.clone()));
            Some(release)
        }
        Err(err) => {
            tracing::warn!(error = %err, "client release check failed");
            let stale = cache.stale();
            cache.store(RETRY, stale.clone());
            stale
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_assets_of_the_version() {
        assert!(is_version_asset("kinovna-tizen-0.1.28.wgt", "0.1.28"));
        assert!(is_version_asset(
            "kinovna-desktop-0.1.28-linux-amd64.deb",
            "0.1.28"
        ));
        assert!(!is_version_asset("kinovna-tizen-0.1.25.wgt", "0.1.28"));
        assert!(!is_version_asset("kinovna-tizen-dev-509f33d.wgt", "0.1.28"));
        assert!(!is_version_asset("kinovna-tizen-0.1.281.wgt", "0.1.28"));
    }

    #[test]
    fn recognises_release_assets() {
        let cases = [
            ("kinovna-android-0.1.16.apk", Some(Platform::Android)),
            ("kinovna-androidtv-0.1.16.apk", Some(Platform::Androidtv)),
            (
                "kinovna-desktop-0.1.16-windows-x64-setup.exe",
                Some(Platform::Windows),
            ),
            (
                "kinovna-desktop-0.1.16-macos-arm64.dmg",
                Some(Platform::Macos),
            ),
            (
                "kinovna-desktop-0.1.16-linux-x86_64.AppImage",
                Some(Platform::Linux),
            ),
            (
                "kinovna-desktop-0.1.16-linux-amd64.deb",
                Some(Platform::Linux),
            ),
            ("kinovna-webos-0.1.16.ipk", Some(Platform::Webos)),
            ("kinovna-tizen-0.1.16.wgt", Some(Platform::Tizen)),
            ("kinovna-ios-0.1.16-unsigned.ipa", Some(Platform::Ios)),
            ("kinovna-tvos-0.1.16-unsigned.ipa", Some(Platform::Tvos)),
            ("SHA256SUMS", None),
        ];
        for (name, platform) in cases {
            assert_eq!(asset_platform(name), platform, "{name}");
        }
    }
}
