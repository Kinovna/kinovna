//! Sources from services (kind `link`, provided by plugins): `media_files.source_config` holds only a link
//! to a file in the service (encrypted, may contain the file password) and its name. The direct link
//! is created by the extension only on use – by the account of the user who is playing – and the core keeps it in
//! memory while it is valid. After that the source behaves like a direct HTTP link.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use kinovna_db::files::FileRow;
use kinovna_domain::crypto::Keyring;
use kinovna_extensions::links::{LinkSourceSpec, ResolvedLink};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::sources::{decrypt_config, encrypt_config, ext_error};
use crate::state::AppState;

/// Source kind in `media_files.source_kind`.
pub const LINK: &str = "link";
/// Validity of a direct link when the service does not specify one.
const DEFAULT_TTL: Duration = Duration::from_secs(15 * 60);
/// The link is renewed ahead of time (playback is about to open another range).
const MARGIN: Duration = Duration::from_secs(60);
const MAX_TTL: Duration = Duration::from_secs(3600);

/// File and user (`None` = background job).
type LinkKey = (Uuid, Option<Uuid>);

/// Direct links by file and user, with the moment until which they are valid.
#[derive(Default)]
pub struct LinkCache(Mutex<HashMap<LinkKey, (Instant, ResolvedLink)>>);

impl LinkCache {
    fn get(&self, key: LinkKey) -> Option<ResolvedLink> {
        let mut map = self.0.lock().expect("link cache");
        let now = Instant::now();
        map.retain(|_, (until, _)| *until > now);
        map.get(&key).map(|(_, link)| link.clone())
    }

    fn put(&self, key: LinkKey, link: ResolvedLink) {
        let ttl = link
            .expires_in
            .map(Duration::from_secs)
            .unwrap_or(DEFAULT_TTL)
            .saturating_sub(MARGIN)
            .clamp(Duration::from_secs(30), MAX_TTL);
        self.0
            .lock()
            .expect("link cache")
            .insert(key, (Instant::now() + ttl, link));
    }
}

/// Source kinds from services that installed extensions support.
pub fn sources(state: &AppState) -> Vec<LinkSourceSpec> {
    state
        .extensions()
        .link_resolvers()
        .iter()
        .flat_map(|r| r.sources().to_vec())
        .collect()
}

/// Link → direct link via an extension (`input` = user input or a stored reference).
pub async fn resolve(
    state: &AppState,
    source: &str,
    user: Option<Uuid>,
    input: &Value,
) -> AppResult<ResolvedLink> {
    let resolver = state.extensions().link_resolver(source).ok_or_else(|| {
        AppError::Unavailable(format!(
            "source type {source} is not available (is its plugin enabled?)"
        ))
    })?;
    let link = resolver
        .resolve(source, user, input)
        .await
        .map_err(|e| ext_error("link", e))?;
    if !link.url.starts_with("https://") && !link.url.starts_with("http://") {
        return Err(AppError::Unavailable(format!(
            "{source} returned an invalid link"
        )));
    }
    Ok(link)
}

/// Stored form of the source (`media_files.source_config`).
pub fn stored_config(keyring: &Keyring, source: &str, link: &ResolvedLink) -> Value {
    json!({
        "source": source,
        "reference": STANDARD.encode(encrypt_config(keyring, &link.reference)),
        "name": link.file_name,
    })
}

/// Source kind and the link in the service from the stored configuration.
fn reference(keyring: &Keyring, config: &Value) -> AppResult<(String, Value)> {
    let source = config
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| AppError::Unavailable("link source is missing".into()))?;
    let encrypted = config
        .get("reference")
        .and_then(Value::as_str)
        .and_then(|r| STANDARD.decode(r).ok())
        .ok_or_else(|| AppError::Unavailable("link reference is missing".into()))?;
    Ok((source.to_owned(), decrypt_config(keyring, &encrypted)?))
}

/// File name of a source from a service.
pub fn file_name(file: &FileRow) -> Option<String> {
    file.source_config
        .as_ref()
        .and_then(|c| c.0.get("name"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Direct link of a stored file for a user (from memory while valid).
pub async fn resolve_file(
    state: &AppState,
    file: &FileRow,
    user: Option<Uuid>,
) -> AppResult<ResolvedLink> {
    let key = (file.id, user);
    if let Some(link) = state.links().get(key) {
        return Ok(link);
    }
    let config = file
        .source_config
        .as_ref()
        .map(|c| c.0.clone())
        .unwrap_or_default();
    let keyring = state.secrets().current().keyring().clone();
    let (source, reference) = reference(&keyring, &config)?;
    let link = resolve(state, &source, user, &reference).await?;
    state.links().put(key, link.clone());
    Ok(link)
}
