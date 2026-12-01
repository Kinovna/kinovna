//! Encryption of secret values (AES-256-GCM) and helper cryptographic functions.
//!
//! The ciphertext has the form `enc:v1:<key_id>:<base64url(nonce ‖ ciphertext)>`. The key ID enables
//! safe rotation: a new key is added, values are re-encrypted and only then is the old key removed.

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

const PREFIX: &str = "enc:v1:";
const NONCE_LEN: usize = 12;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("value is not encrypted")]
    NotEncrypted,
    #[error("unknown encryption key {0}")]
    UnknownKey(String),
    #[error("malformed ciphertext")]
    Malformed,
    #[error("decryption failed")]
    Decrypt,
    #[error("invalid key length")]
    InvalidKey,
}

/// 32 random bytes.
pub fn random_key() -> [u8; 32] {
    rand::random()
}

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(s).ok()
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// Constant-time comparison.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn is_encrypted(value: &str) -> bool {
    value.starts_with(PREFIX)
}

/// AES key with an identifier.
#[derive(Clone)]
pub struct AesKey {
    pub id: String,
    cipher: Aes256Gcm,
}

impl std::fmt::Debug for AesKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AesKey")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl AesKey {
    pub fn new(id: impl Into<String>, key: &[u8]) -> Result<Self, CryptoError> {
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::InvalidKey)?;
        Ok(Self {
            id: id.into(),
            cipher,
        })
    }
}

/// Key set: encryption always uses the active (first) key, decryption goes by the ID in the text.
#[derive(Debug, Clone)]
pub struct Keyring {
    keys: Vec<AesKey>,
}

impl Keyring {
    /// `keys[0]` is the active key.
    pub fn new(keys: Vec<AesKey>) -> Self {
        assert!(!keys.is_empty(), "keyring needs at least one key");
        Self { keys }
    }

    pub fn active_id(&self) -> &str {
        &self.keys[0].id
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> String {
        let key = &self.keys[0];
        let nonce_bytes: [u8; NONCE_LEN] = rand::random();
        let ciphertext = key
            .cipher
            .encrypt(&Nonce::from(nonce_bytes), plaintext)
            .expect("AES-GCM encryption cannot fail for in-memory buffers");
        let mut payload = Vec::with_capacity(NONCE_LEN + ciphertext.len());
        payload.extend_from_slice(&nonce_bytes);
        payload.extend_from_slice(&ciphertext);
        format!("{PREFIX}{}:{}", key.id, b64(&payload))
    }

    pub fn encrypt_str(&self, plaintext: &str) -> String {
        self.encrypt(plaintext.as_bytes())
    }

    pub fn decrypt(&self, value: &str) -> Result<Vec<u8>, CryptoError> {
        let rest = value
            .strip_prefix(PREFIX)
            .ok_or(CryptoError::NotEncrypted)?;
        let (id, data) = rest.split_once(':').ok_or(CryptoError::Malformed)?;
        let key = self
            .keys
            .iter()
            .find(|k| k.id == id)
            .ok_or_else(|| CryptoError::UnknownKey(id.to_owned()))?;
        let payload = b64_decode(data).ok_or(CryptoError::Malformed)?;
        if payload.len() < NONCE_LEN {
            return Err(CryptoError::Malformed);
        }
        let (nonce, ciphertext) = payload.split_at(NONCE_LEN);
        let nonce: [u8; NONCE_LEN] = nonce.try_into().map_err(|_| CryptoError::Malformed)?;
        key.cipher
            .decrypt(&Nonce::from(nonce), ciphertext)
            .map_err(|_| CryptoError::Decrypt)
    }

    pub fn decrypt_str(&self, value: &str) -> Result<String, CryptoError> {
        String::from_utf8(self.decrypt(value)?).map_err(|_| CryptoError::Decrypt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(ids: &[&str]) -> Keyring {
        Keyring::new(
            ids.iter()
                .map(|id| AesKey::new(*id, &random_key()).unwrap())
                .collect(),
        )
    }

    #[test]
    fn roundtrip() {
        let ring = ring(&["k1"]);
        let enc = ring.encrypt_str("Bearer tajny-token");
        assert!(is_encrypted(&enc));
        assert!(!enc.contains("tajny"));
        assert_eq!(ring.decrypt_str(&enc).unwrap(), "Bearer tajny-token");
    }

    #[test]
    fn nonce_is_unique() {
        let ring = ring(&["k1"]);
        assert_ne!(ring.encrypt_str("x"), ring.encrypt_str("x"));
    }

    #[test]
    fn old_key_still_decrypts_during_rotation() {
        let old = AesKey::new("old", &random_key()).unwrap();
        let new = AesKey::new("new", &random_key()).unwrap();
        let enc = Keyring::new(vec![old.clone()]).encrypt_str("hodnota");
        let rotating = Keyring::new(vec![new.clone(), old]);
        assert_eq!(rotating.decrypt_str(&enc).unwrap(), "hodnota");
        assert!(rotating.encrypt_str("x").starts_with("enc:v1:new:"));
        assert_eq!(
            Keyring::new(vec![new]).decrypt_str(&enc),
            Err(CryptoError::UnknownKey("old".into()))
        );
    }

    #[test]
    fn tampering_is_detected() {
        let ring = ring(&["k1"]);
        let mut enc = ring.encrypt_str("hodnota");
        let last = enc.pop().unwrap();
        enc.push(if last == 'A' { 'B' } else { 'A' });
        assert!(ring.decrypt_str(&enc).is_err());
        assert_eq!(ring.decrypt_str("plain"), Err(CryptoError::NotEncrypted));
    }

    #[test]
    fn constant_time_eq_works() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
