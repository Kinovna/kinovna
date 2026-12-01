//! HTTP source against a test server: Range, no Range, required header,
//! redirect, 404 and SSRF protection (server specification 5.23).

use std::collections::HashMap;

use futures_util::TryStreamExt;
use uuid::Uuid;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;

struct Settings(HashMap<&'static str, serde_json::Value>);

impl SettingsView for Settings {
    fn get(&self, key: &str) -> Option<serde_json::Value> {
        self.0.get(key).cloned()
    }
}

fn source(allow_private: bool) -> HttpSource {
    HttpSource::new(Arc::new(Settings(HashMap::from([
        (keys::HTTP_ALLOW_PRIVATE, json!(allow_private)),
        (keys::HTTP_MAX_REDIRECTS, json!(2)),
        (keys::HTTP_CONNECT_TIMEOUT, json!(5)),
    ]))))
}

fn data() -> Vec<u8> {
    (0..10_000u32).map(|i| (i % 253) as u8).collect()
}

/// Responds to Range like a regular file server.
struct RangeServer(Vec<u8>);

impl Respond for RangeServer {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let len = self.0.len();
        let range = req
            .headers
            .get("range")
            .and_then(|v| v.to_str().ok())
            .and_then(|r| r.strip_prefix("bytes="));
        let Some((a, b)) = range.and_then(|r| r.split_once('-')) else {
            return ResponseTemplate::new(200)
                .insert_header("accept-ranges", "bytes")
                .insert_header("etag", "\"v1\"")
                .set_body_bytes(self.0.clone());
        };
        let start: usize = a.parse().unwrap();
        let end: usize = b.parse().map_or(len - 1, |e: usize| e.min(len - 1));
        ResponseTemplate::new(206)
            .insert_header(
                "content-range",
                format!("bytes {start}-{end}/{len}").as_str(),
            )
            .insert_header("accept-ranges", "bytes")
            .set_body_bytes(self.0[start..=end].to_vec())
    }
}

fn stored(url: String, headers: &[(&str, &str)], size: u64) -> StoredSource {
    let headers: BTreeMap<String, String> = headers
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();
    StoredSource {
        media_file_id: Uuid::nil(),
        kind: KIND.into(),
        config: json!({ "url": url, "headers": headers }),
        size: Some(size),
        etag: None,
    }
}

async fn read(stream: ByteStream) -> Vec<u8> {
    stream
        .try_fold(Vec::new(), |mut acc, c| async move {
            acc.extend_from_slice(&c);
            Ok(acc)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn validates_and_reads_ranges() {
    let server = MockServer::start().await;
    Mock::given(path("/files/Duna%202021.mkv"))
        .respond_with(RangeServer(data()))
        .mount(&server)
        .await;
    let http = source(true);
    let url = format!("{}/files/Duna%202021.mkv?token=abc", server.uri());
    let spec = SourceSpec {
        kind: KIND.into(),
        config: json!({ "url": url }),
    };
    let info = http.validate(&spec).await.unwrap();
    assert_eq!(info.size, Some(10_000));
    assert!(info.supports_range);
    assert_eq!(info.file_name.as_deref(), Some("Duna 2021.mkv"));
    assert!(info.warnings.is_empty());

    let src = stored(url, &[], 10_000);
    assert_eq!(read(http.open(&src, None).await.unwrap()).await, data());
    let part = http
        .open(
            &src,
            Some(ByteRange {
                start: 100,
                end: Some(199),
            }),
        )
        .await
        .unwrap();
    assert_eq!(read(part).await, data()[100..200]);
    let tail = http
        .open(
            &src,
            Some(ByteRange {
                start: 9_990,
                end: None,
            }),
        )
        .await
        .unwrap();
    assert_eq!(read(tail).await, data()[9_990..]);

    let input = http.ffmpeg_input(&src).unwrap();
    assert!(input.is_network);
    assert!(input.pre_input_args.contains(&"-reconnect".to_owned()));
}

#[tokio::test]
async fn server_without_range_support() {
    let server = MockServer::start().await;
    Mock::given(path("/plain.mkv"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(data()))
        .mount(&server)
        .await;
    let http = source(true);
    let url = format!("{}/plain.mkv", server.uri());
    let info = http
        .validate(&SourceSpec {
            kind: KIND.into(),
            config: json!({ "url": url }),
        })
        .await
        .unwrap();
    assert!(!info.supports_range);
    assert_eq!(info.warnings, ["no_range"]);
    let src = stored(url, &[], 10_000);
    // the start of the file works even without Range, a slice does not
    let head = http
        .open(
            &src,
            Some(ByteRange {
                start: 0,
                end: Some(99),
            }),
        )
        .await
        .unwrap();
    assert_eq!(read(head).await, data()[..100]);
    assert!(matches!(
        http.open(
            &src,
            Some(ByteRange {
                start: 50,
                end: Some(99)
            })
        )
        .await,
        Err(ExtError::Unsupported(_))
    ));
}

#[tokio::test]
async fn required_authorization_header() {
    let server = MockServer::start().await;
    Mock::given(path("/secure.mkv"))
        .and(header("authorization", "Bearer tajne"))
        .respond_with(RangeServer(data()))
        .mount(&server)
        .await;
    Mock::given(path("/secure.mkv"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    let http = source(true);
    let url = format!("{}/secure.mkv", server.uri());
    let without = SourceSpec {
        kind: KIND.into(),
        config: json!({ "url": url }),
    };
    assert!(matches!(
        http.validate(&without).await,
        Err(ExtError::Unauthorized(_))
    ));
    let with = SourceSpec {
        kind: KIND.into(),
        config: json!({ "url": url, "headers": { "Authorization": "Bearer tajne" } }),
    };
    assert_eq!(http.validate(&with).await.unwrap().size, Some(10_000));

    let src = stored(url, &[("Authorization", "Bearer tajne")], 10_000);
    let input = http.ffmpeg_input(&src).unwrap();
    assert!(
        input
            .pre_input_args
            .iter()
            .any(|a| a.contains("Authorization: Bearer tajne"))
    );
    // the error message must not contain the header
    let err = http.validate(&without).await.unwrap_err().to_string();
    assert!(!err.contains("tajne"));
}

#[tokio::test]
async fn redirects_are_followed_up_to_limit() {
    let server = MockServer::start().await;
    Mock::given(path("/a"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/b"))
        .mount(&server)
        .await;
    Mock::given(path("/b"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/c"))
        .mount(&server)
        .await;
    Mock::given(path("/c"))
        .respond_with(RangeServer(data()))
        .mount(&server)
        .await;
    Mock::given(path("/loop"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "/loop"))
        .mount(&server)
        .await;
    Mock::given(path("/ftp"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "ftp://example.com/x"))
        .mount(&server)
        .await;
    let http = source(true);
    let spec = |p: &str| SourceSpec {
        kind: KIND.into(),
        config: json!({ "url": format!("{}{p}", server.uri()) }),
    };
    assert_eq!(http.validate(&spec("/a")).await.unwrap().size, Some(10_000));
    assert!(http.validate(&spec("/loop")).await.is_err());
    assert!(http.validate(&spec("/ftp")).await.is_err());
}

#[tokio::test]
async fn not_found_and_unreachable() {
    let server = MockServer::start().await;
    Mock::given(method("HEAD"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let http = source(true);
    let spec = SourceSpec {
        kind: KIND.into(),
        config: json!({ "url": format!("{}/nic.mkv", server.uri()) }),
    };
    assert!(matches!(
        http.validate(&spec).await,
        Err(ExtError::NotFound)
    ));
    let src = stored("http://127.0.0.1:1/x.mkv".into(), &[], 1);
    let health = http.health(&src).await.unwrap();
    assert_eq!(health.status, SourceStatus::Unreachable);
}

#[tokio::test]
async fn private_networks_are_blocked_by_default() {
    let server = MockServer::start().await;
    Mock::given(path("/x.mkv"))
        .respond_with(RangeServer(data()))
        .mount(&server)
        .await;
    let http = source(false);
    for url in [
        format!("{}/x.mkv", server.uri()),
        "http://localhost/x.mkv".to_owned(),
        "http://10.0.0.5/x.mkv".to_owned(),
        "http://[::1]/x.mkv".to_owned(),
        "http://169.254.169.254/latest/meta-data".to_owned(),
        "ftp://example.com/x.mkv".to_owned(),
        "file:///etc/passwd".to_owned(),
    ] {
        let spec = SourceSpec {
            kind: KIND.into(),
            config: json!({ "url": url }),
        };
        assert!(
            matches!(http.validate(&spec).await, Err(ExtError::Invalid(_))),
            "{url}"
        );
    }
}

#[test]
fn private_ranges() {
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.1",
        "192.168.1.1",
        "169.254.1.1",
        "100.64.0.1",
        "0.0.0.0",
        "::1",
        "fc00::1",
        "fe80::1",
        "::ffff:192.168.1.1",
    ] {
        assert!(is_private(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
        assert!(!is_private(ip.parse().unwrap()), "{ip}");
    }
}

#[test]
fn redirect_checks() {
    let check = |u: &str, allow| check_url(&Url::parse(u).unwrap(), allow);
    assert!(check("https://cdn.example.com/a.mkv", false).is_ok());
    assert!(check("http://192.168.1.10/a.mkv", false).is_err());
    assert!(check("http://192.168.1.10/a.mkv", true).is_ok());
    assert!(check("ftp://example.com/a", true).is_err());
}
