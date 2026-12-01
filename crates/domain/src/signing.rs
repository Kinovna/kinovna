//! Signed URLs for stream, HLS and subtitles (server specification 5.15):
//! `sig = base64url(HMAC-SHA256(secret, path | user_id | exp))`, query `uid`, `exp`, `sig`.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use uuid::Uuid;

use crate::crypto::{b64, b64_decode};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    pub uid: Uuid,
    /// Unix timestamp of the expiry.
    pub exp: i64,
    pub sig: String,
}

impl Signature {
    /// Query string without the leading `?`.
    pub fn query(&self) -> String {
        format!("uid={}&exp={}&sig={}", self.uid, self.exp, self.sig)
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SignatureError {
    #[error("signature expired")]
    Expired,
    #[error("invalid signature")]
    Invalid,
}

fn mac(secret: &[u8], path: &str, uid: Uuid, exp: i64) -> HmacSha256 {
    let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC accepts any key length");
    mac.update(path.as_bytes());
    mac.update(b"|");
    mac.update(uid.to_string().as_bytes());
    mac.update(b"|");
    mac.update(exp.to_string().as_bytes());
    mac
}

pub fn sign(secret: &[u8], path: &str, uid: Uuid, exp: i64) -> Signature {
    let sig = b64(&mac(secret, path, uid, exp).finalize().into_bytes());
    Signature { uid, exp, sig }
}

/// Verifies the signature for `path` at time `now` (unix timestamp).
pub fn verify(
    secret: &[u8],
    path: &str,
    signature: &Signature,
    now: i64,
) -> Result<(), SignatureError> {
    let raw = b64_decode(&signature.sig).ok_or(SignatureError::Invalid)?;
    mac(secret, path, signature.uid, signature.exp)
        .verify_slice(&raw)
        .map_err(|_| SignatureError::Invalid)?;
    if signature.exp < now {
        return Err(SignatureError::Expired);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"0123456789abcdef0123456789abcdef";
    const PATH: &str = "/api/v1/stream/0190f0c4-0000-7000-8000-000000000000";

    #[test]
    fn valid_signature() {
        let uid = Uuid::now_v7();
        let s = sign(SECRET, PATH, uid, 2_000);
        assert_eq!(verify(SECRET, PATH, &s, 1_000), Ok(()));
        assert!(s.query().starts_with(&format!("uid={uid}&exp=2000&sig=")));
    }

    #[test]
    fn expired_signature() {
        let s = sign(SECRET, PATH, Uuid::now_v7(), 1_000);
        assert_eq!(
            verify(SECRET, PATH, &s, 1_001),
            Err(SignatureError::Expired)
        );
    }

    #[test]
    fn tampered_fields_are_rejected() {
        let uid = Uuid::now_v7();
        let s = sign(SECRET, PATH, uid, 2_000);
        let other_path = verify(SECRET, "/api/v1/stream/jiny", &s, 0);
        let other_user = verify(
            SECRET,
            PATH,
            &Signature {
                uid: Uuid::now_v7(),
                ..s.clone()
            },
            0,
        );
        let longer = verify(
            SECRET,
            PATH,
            &Signature {
                exp: 9_999,
                ..s.clone()
            },
            0,
        );
        let other_key = verify(b"jiny-klic", PATH, &s, 0);
        let garbage = verify(
            SECRET,
            PATH,
            &Signature {
                sig: "!!".into(),
                ..s
            },
            0,
        );
        for res in [other_path, other_user, longer, other_key, garbage] {
            assert_eq!(res, Err(SignatureError::Invalid));
        }
    }
}
