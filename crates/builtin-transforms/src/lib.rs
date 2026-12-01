//! Built-in stream transforms (server specification 5.24, 5.23).
//!
//! - `xor-header`: XOR of the first N bytes with a key. The length does not change.
//! - `xor-header-padded`: a length-changing variant. The encoded region has an extra 16 B prefix
//!   (like an IV), decoded to N bytes.
//!
//! Used for core tests (`TransformedSource`) and as a template for real implementations.

use kinovna_extensions::source::SourceInfo;
use kinovna_extensions::transform::{StreamTransform, TransformConfig, TransformLayout};
use kinovna_extensions::types::JsonSchema;
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde::Deserialize;
use serde_json::json;

pub const XOR_HEADER: &str = "xor-header";
pub const XOR_HEADER_PADDED: &str = "xor-header-padded";
/// Length of the `xor-header-padded` variant prefix.
pub const PAD_LEN: u64 = 16;
/// Marker at the start of the `xor-header-padded` prefix for automatic detection.
pub const PAD_MAGIC: &[u8; 4] = b"KXH1";

#[derive(Deserialize)]
struct XorConfig {
    /// Key in hex.
    key: String,
    #[serde(default = "default_length")]
    length: u64,
}

fn default_length() -> u64 {
    1024
}

impl XorConfig {
    fn parse(cfg: &TransformConfig) -> ExtResult<(Vec<u8>, u64)> {
        let c: XorConfig = serde_json::from_value(cfg.0.clone())
            .map_err(|_| ExtError::Invalid("config must contain a hex key (key)".into()))?;
        let key =
            hex::decode(c.key.trim()).map_err(|_| ExtError::Invalid("key must be hex".into()))?;
        if key.is_empty() {
            return Err(ExtError::Invalid("key must not be empty".into()));
        }
        if !(1..=1024 * 1024).contains(&c.length) {
            return Err(ExtError::Invalid(
                "header length must be 1 B to 1 MiB".into(),
            ));
        }
        Ok((key, c.length))
    }
}

/// XOR of data with a (repeated) key. Symmetric: the same function encodes and decodes.
pub fn xor(data: &[u8], key: &[u8]) -> Vec<u8> {
    data.iter()
        .zip(key.iter().cycle())
        .map(|(d, k)| d ^ k)
        .collect()
}

fn schema() -> JsonSchema {
    JsonSchema(json!({
        "type": "object",
        "required": ["key"],
        "properties": {
            "key": { "type": "string", "title": "Key (hex)", "writeOnly": true, "format": "password" },
            "length": { "type": "integer", "title": "Header length (B)", "minimum": 1, "maximum": 1048576, "default": 1024 }
        },
        "additionalProperties": false
    }))
}

pub struct XorHeader;

#[async_trait]
impl StreamTransform for XorHeader {
    fn id(&self) -> &str {
        XOR_HEADER
    }

    fn config_schema(&self) -> JsonSchema {
        schema()
    }

    async fn layout(
        &self,
        cfg: &TransformConfig,
        _src: &SourceInfo,
        _head: &[u8],
    ) -> ExtResult<TransformLayout> {
        let (_, length) = XorConfig::parse(cfg)?;
        Ok(TransformLayout {
            encoded_head_len: length,
            decoded_head_len: length,
        })
    }

    async fn decode_head(&self, cfg: &TransformConfig, encoded: &[u8]) -> ExtResult<Vec<u8>> {
        let (key, _) = XorConfig::parse(cfg)?;
        Ok(xor(encoded, &key))
    }
}

pub struct XorHeaderPadded;

/// Encodes the header for `xor-header-padded` (tests): `MAGIC ‖ 12 B zeros ‖ xor(head)`.
pub fn encode_padded(head: &[u8], key: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(head.len() + PAD_LEN as usize);
    out.extend_from_slice(PAD_MAGIC);
    out.extend_from_slice(&[0u8; PAD_LEN as usize - PAD_MAGIC.len()]);
    out.extend(xor(head, key));
    out
}

#[async_trait]
impl StreamTransform for XorHeaderPadded {
    fn id(&self) -> &str {
        XOR_HEADER_PADDED
    }

    fn config_schema(&self) -> JsonSchema {
        schema()
    }

    fn detect(&self, head: &[u8]) -> bool {
        head.starts_with(PAD_MAGIC)
    }

    async fn layout(
        &self,
        cfg: &TransformConfig,
        _src: &SourceInfo,
        _head: &[u8],
    ) -> ExtResult<TransformLayout> {
        let (_, length) = XorConfig::parse(cfg)?;
        Ok(TransformLayout {
            encoded_head_len: length + PAD_LEN,
            decoded_head_len: length,
        })
    }

    async fn decode_head(&self, cfg: &TransformConfig, encoded: &[u8]) -> ExtResult<Vec<u8>> {
        let (key, _) = XorConfig::parse(cfg)?;
        if encoded.len() < PAD_LEN as usize || !encoded.starts_with(PAD_MAGIC) {
            return Err(ExtError::Invalid(
                "source does not have the expected prefix".into(),
            ));
        }
        Ok(xor(&encoded[PAD_LEN as usize..], &key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(length: u64) -> TransformConfig {
        TransformConfig(json!({ "key": "a1b2c3", "length": length }))
    }

    fn info() -> SourceInfo {
        SourceInfo {
            size: Some(10_000),
            supports_range: true,
            content_type: None,
            etag: None,
            modified_at: None,
            file_name: None,
            warnings: vec![],
        }
    }

    #[tokio::test]
    async fn xor_roundtrip() {
        let head: Vec<u8> = (0..32u8).collect();
        let encoded = xor(&head, &[0xa1, 0xb2, 0xc3]);
        assert_ne!(encoded, head);
        assert_eq!(
            XorHeader.decode_head(&cfg(32), &encoded).await.unwrap(),
            head
        );
        let layout = XorHeader.layout(&cfg(32), &info(), &[]).await.unwrap();
        assert_eq!((layout.encoded_head_len, layout.decoded_head_len), (32, 32));
    }

    #[tokio::test]
    async fn padded_changes_length_and_detects() {
        let head: Vec<u8> = (0..32u8).collect();
        let encoded = encode_padded(&head, &[0xa1, 0xb2, 0xc3]);
        assert!(XorHeaderPadded.detect(&encoded));
        assert!(!XorHeaderPadded.detect(&head));
        assert_eq!(
            XorHeaderPadded
                .decode_head(&cfg(32), &encoded)
                .await
                .unwrap(),
            head
        );
        let layout = XorHeaderPadded
            .layout(&cfg(32), &info(), &[])
            .await
            .unwrap();
        assert_eq!((layout.encoded_head_len, layout.decoded_head_len), (48, 32));
    }

    #[tokio::test]
    async fn invalid_config_does_not_leak_key() {
        let bad = TransformConfig(json!({ "key": "tajny-neplatny-klic" }));
        let err = XorHeader.decode_head(&bad, &[1, 2, 3]).await.unwrap_err();
        assert!(!err.to_string().contains("tajny"));
        assert!(format!("{bad:?}").contains("redacted"));
    }
}
