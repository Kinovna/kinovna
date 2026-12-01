//! Direct HTTP(S) link as a source (server specification 5.5.4, 5.11).
//!
//! - Only `http` and `https` schemes, also after a redirect. The number of redirects follows settings.
//! - Without `allow_private_networks`, localhost and private ranges are rejected (SSRF), also
//!   after DNS resolution (custom resolver) and after a redirect.
//! - Headers (Authorization, Cookie) are supplied by the core decrypted in the configuration, never logged.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use futures_util::TryStreamExt;
use kinovna_domain::settings::keys;
use kinovna_extensions::host::SettingsView;
use kinovna_extensions::source::{
    ByteRange, ByteStream, FfmpegInput, SourceHealth, SourceInfo, SourceProvider, SourceSpec,
    SourceStatus, StoredSource,
};
use kinovna_extensions::types::JsonSchema;
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::{StatusCode, Url, redirect};
use serde::Deserialize;
use serde_json::json;

pub const KIND: &str = "http";

/// HTTP source configuration (headers already decrypted by the core).
#[derive(Debug, Deserialize)]
pub struct HttpConfig {
    pub url: String,
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
}

impl HttpConfig {
    fn parse(config: &serde_json::Value) -> ExtResult<Self> {
        serde_json::from_value(config.clone())
            .map_err(|_| ExtError::Invalid("invalid HTTP source config".into()))
    }
}

/// Is the address outside the public internet (localhost, private, link-local, CGNAT, multicast...)?
pub fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_documentation()
                || o[0] == 0
                || (o[0] == 100 && (64..128).contains(&o[1]))
                || (o[0] == 198 && (o[1] == 18 || o[1] == 19))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private(IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (first & 0xfe00) == 0xfc00
                || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Validates the scheme and (for an IP address in the URL) the address range. The hostname is checked by the resolver.
pub fn check_url(url: &Url, allow_private: bool) -> Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err("only http and https schemes are allowed".into());
    }
    let host = url.host_str().ok_or("URL has no host")?;
    if !allow_private {
        let bare = host.trim_start_matches('[').trim_end_matches(']');
        if let Ok(ip) = bare.parse::<IpAddr>()
            && is_private(ip)
        {
            return Err("private network addresses are not allowed".into());
        }
        if host.eq_ignore_ascii_case("localhost")
            || host.to_ascii_lowercase().ends_with(".localhost")
        {
            return Err("private network addresses are not allowed".into());
        }
    }
    Ok(())
}

/// DNS resolver that drops private addresses without `allow_private_networks`.
struct GuardedResolver {
    allow_private: bool,
}

impl Resolve for GuardedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let allow_private = self.allow_private;
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs: Vec<SocketAddr> =
                tokio::net::lookup_host((host.as_str(), 0)).await?.collect();
            let allowed: Vec<SocketAddr> = addrs
                .into_iter()
                .filter(|a| allow_private || !is_private(a.ip()))
                .collect();
            if allowed.is_empty() {
                return Err("address points to a private network or does not exist".into());
            }
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ClientKey {
    allow_private: bool,
    connect_timeout: u64,
    max_redirects: usize,
}

pub struct HttpSource {
    settings: Arc<dyn SettingsView>,
    client: Mutex<Option<(ClientKey, reqwest::Client)>>,
}

fn headers(cfg: &HttpConfig) -> ExtResult<HeaderMap> {
    let mut map = HeaderMap::new();
    for (name, value) in &cfg.headers {
        let name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| ExtError::Invalid("invalid header name".into()))?;
        let mut value = HeaderValue::from_str(value)
            .map_err(|_| ExtError::Invalid("invalid header value".into()))?;
        value.set_sensitive(true);
        map.insert(name, value);
    }
    Ok(map)
}

fn net_error(err: reqwest::Error) -> ExtError {
    // The reqwest error text may contain a URL with a token in the query, so only the category.
    if err.is_timeout() {
        ExtError::Unavailable("source did not respond in time".into())
    } else if err.is_redirect() {
        ExtError::Invalid("redirect not allowed".into())
    } else if err.is_connect() {
        ExtError::Unavailable("cannot connect to the source".into())
    } else {
        ExtError::Unavailable("connection error with the source".into())
    }
}

fn status_error(status: StatusCode) -> ExtError {
    match status.as_u16() {
        404 | 410 => ExtError::NotFound,
        401 | 403 => {
            ExtError::Unauthorized(format!("source denied access (HTTP {})", status.as_u16()))
        }
        s => ExtError::Unavailable(format!("source returned HTTP {s}")),
    }
}

fn file_name(url: &Url) -> Option<String> {
    let last = url.path_segments()?.rfind(|s| !s.is_empty())?;
    Some(
        percent_encoding::percent_decode_str(last)
            .decode_utf8_lossy()
            .into_owned(),
    )
}

/// Limits the stream to `limit` bytes (the server ignored Range and returned the whole file from the start).
fn limit(stream: ByteStream, limit: u64) -> ByteStream {
    let mut remaining = limit;
    Box::pin(
        stream
            .map_ok(move |chunk: Bytes| {
                let take = remaining.min(chunk.len() as u64) as usize;
                remaining -= take as u64;
                chunk.slice(..take)
            })
            .try_take_while(|c| futures_util::future::ready(Ok(!c.is_empty()))),
    )
}

impl HttpSource {
    pub fn new(settings: Arc<dyn SettingsView>) -> Self {
        Self {
            settings,
            client: Mutex::new(None),
        }
    }

    fn allow_private(&self) -> bool {
        self.settings
            .get_bool(keys::HTTP_ALLOW_PRIVATE)
            .unwrap_or(false)
    }

    /// Client according to current settings (a new one is created when settings change).
    fn client(&self) -> reqwest::Client {
        let key = ClientKey {
            allow_private: self.allow_private(),
            connect_timeout: self
                .settings
                .get_u64(keys::HTTP_CONNECT_TIMEOUT)
                .unwrap_or(10),
            max_redirects: self.settings.get_u64(keys::HTTP_MAX_REDIRECTS).unwrap_or(5) as usize,
        };
        let mut cached = self.client.lock().expect("http client lock");
        if let Some((k, c)) = cached.as_ref()
            && *k == key
        {
            return c.clone();
        }
        let (allow_private, max_redirects) = (key.allow_private, key.max_redirects);
        let policy = redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > max_redirects {
                return attempt.error("too many redirects");
            }
            match check_url(attempt.url(), allow_private) {
                Ok(()) => attempt.follow(),
                Err(e) => attempt.error(e),
            }
        });
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(key.connect_timeout))
            .read_timeout(Duration::from_secs(60))
            .redirect(policy)
            .dns_resolver(Arc::new(GuardedResolver { allow_private }))
            .user_agent(concat!("Kinovna/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest client");
        *cached = Some((key, client.clone()));
        client
    }

    fn url(&self, cfg: &HttpConfig) -> ExtResult<Url> {
        let url =
            Url::parse(cfg.url.trim()).map_err(|_| ExtError::Invalid("invalid URL".into()))?;
        check_url(&url, self.allow_private()).map_err(ExtError::Invalid)?;
        Ok(url)
    }

    /// Understandable error for a host that leads only to a private network.
    /// (The client resolver also guards this on every further connection and after a redirect.)
    async fn preflight(&self, url: &Url) -> ExtResult<()> {
        if self.allow_private() {
            return Ok(());
        }
        let host = url
            .host_str()
            .unwrap_or_default()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        if host.parse::<IpAddr>().is_ok() {
            return Ok(());
        }
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 0))
            .await
            .map_err(|_| ExtError::Unavailable("cannot resolve the source address".into()))?
            .collect();
        if !addrs.is_empty() && addrs.iter().all(|a| is_private(a.ip())) {
            return Err(ExtError::Invalid(
                "address points to a private network".into(),
            ));
        }
        Ok(())
    }

    async fn info(&self, cfg: &HttpConfig) -> ExtResult<SourceInfo> {
        let url = self.url(cfg)?;
        self.preflight(&url).await?;
        let client = self.client();
        let headers = headers(cfg)?;
        let head = client
            .head(url.clone())
            .headers(headers.clone())
            .send()
            .await
            .map_err(net_error)?;
        let mut size = None;
        let mut supports_range = false;
        let mut response_headers = head.headers().clone();
        if head.status().is_success() {
            size = head.content_length().filter(|s| *s > 0);
            supports_range = head
                .headers()
                .get("accept-ranges")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("bytes"));
        } else if !matches!(head.status().as_u16(), 405 | 501 | 403) {
            return Err(status_error(head.status()));
        }
        if size.is_none() || !supports_range {
            // HEAD is not enough: GET with Range: bytes=0-0
            let res = client
                .get(url.clone())
                .headers(headers)
                .header("range", "bytes=0-0")
                .send()
                .await
                .map_err(net_error)?;
            match res.status() {
                StatusCode::PARTIAL_CONTENT => {
                    supports_range = true;
                    size = res
                        .headers()
                        .get("content-range")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.rsplit('/').next())
                        .and_then(|t| t.parse().ok())
                        .or(size);
                }
                s if s.is_success() => size = size.or(res.content_length()),
                s => return Err(status_error(s)),
            }
            response_headers.extend(res.headers().clone());
        }
        let header = |name: &str| {
            response_headers
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
        };
        let mut warnings = Vec::new();
        if !supports_range {
            warnings.push("no_range".to_owned());
        }
        if size.is_none() {
            warnings.push("unknown_size".to_owned());
        }
        Ok(SourceInfo {
            size,
            supports_range,
            content_type: header("content-type"),
            etag: header("etag"),
            modified_at: header("last-modified")
                .and_then(|v| httpdate::parse_http_date(&v).ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
            file_name: file_name(&url),
            warnings,
        })
    }
}

#[async_trait]
impl SourceProvider for HttpSource {
    fn kind(&self) -> &str {
        KIND
    }

    fn config_schema(&self) -> JsonSchema {
        JsonSchema(json!({
            "type": "object",
            "required": ["url"],
            "properties": {
                "url": { "type": "string", "format": "uri", "title": "File URL" },
                "headers": {
                    "type": "object", "title": "HTTP headers", "writeOnly": true,
                    "additionalProperties": { "type": "string" }
                },
                "delivery_mode": { "type": "string", "enum": ["proxy", "redirect"], "default": "proxy" }
            }
        }))
    }

    async fn validate(&self, spec: &SourceSpec) -> ExtResult<SourceInfo> {
        self.info(&HttpConfig::parse(&spec.config)?).await
    }

    async fn open(&self, src: &StoredSource, range: Option<ByteRange>) -> ExtResult<ByteStream> {
        let cfg = HttpConfig::parse(&src.config)?;
        let url = self.url(&cfg)?;
        let mut req = self.client().get(url).headers(headers(&cfg)?);
        if let Some(r) = range {
            let value = match r.end {
                Some(end) => format!("bytes={}-{end}", r.start),
                None => format!("bytes={}-", r.start),
            };
            req = req.header("range", value);
        }
        let res = req.send().await.map_err(net_error)?;
        let status = res.status();
        if !status.is_success() {
            return Err(status_error(status));
        }
        let body: ByteStream = Box::pin(res.bytes_stream().map_err(std::io::Error::other));
        match range {
            // the server sent the whole file instead of the slice
            Some(r) if status == StatusCode::OK && (r.start > 0 || r.end.is_some()) => {
                if r.start > 0 {
                    return Err(ExtError::Unsupported(
                        "source does not support Range".into(),
                    ));
                }
                Ok(limit(body, r.end.map_or(u64::MAX, |e| e + 1)))
            }
            _ => Ok(body),
        }
    }

    fn redirect_url(&self, src: &StoredSource) -> Option<String> {
        let cfg = HttpConfig::parse(&src.config).ok()?;
        // the client would not send the headers and must not see them
        if !cfg.headers.is_empty() {
            return None;
        }
        self.url(&cfg).ok().map(|u| u.to_string())
    }

    fn ffmpeg_input(&self, src: &StoredSource) -> ExtResult<FfmpegInput> {
        let cfg = HttpConfig::parse(&src.config)?;
        let url = self.url(&cfg)?;
        let mut args = Vec::new();
        if !cfg.headers.is_empty() {
            let joined: String = cfg
                .headers
                .iter()
                .map(|(k, v)| format!("{k}: {v}\r\n"))
                .collect();
            args.extend(["-headers".to_owned(), joined]);
        }
        args.extend(
            [
                "-reconnect",
                "1",
                "-reconnect_streamed",
                "1",
                "-reconnect_delay_max",
                "5",
                "-rw_timeout",
                "30000000",
            ]
            .map(str::to_owned),
        );
        Ok(FfmpegInput {
            input: url.to_string(),
            pre_input_args: args,
            is_network: true,
        })
    }

    async fn health(&self, src: &StoredSource) -> ExtResult<SourceHealth> {
        let cfg = HttpConfig::parse(&src.config)?;
        match self.info(&cfg).await {
            Ok(info) => {
                let changed = (info.etag.is_some() && info.etag != src.etag)
                    || (info.size.is_some() && info.size != src.size);
                Ok(SourceHealth {
                    status: SourceStatus::Ok,
                    changed,
                    info: Some(info),
                })
            }
            Err(ExtError::Invalid(e)) => Err(ExtError::Invalid(e)),
            Err(_) => Ok(SourceHealth {
                status: SourceStatus::Unreachable,
                changed: false,
                info: None,
            }),
        }
    }
}

#[cfg(test)]
mod tests;
