//! Passwords, access tokens (JWT HS256), refresh tokens and pairing codes (server specification 5.15).

use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

pub use kinovna_extensions::types::Role;

use crate::crypto::{b64, sha256};

#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    #[error("password hashing failed")]
    Hash,
    #[error("invalid token")]
    InvalidToken,
    #[error("token expired")]
    Expired,
}

pub const MIN_PASSWORD_LEN: usize = 8;

/// argon2id with default parameters, output in PHC format.
pub fn hash_password(password: &str) -> Result<String, AuthError> {
    Argon2::default()
        .hash_password(password.as_bytes())
        .map(|h| h.to_string())
        .map_err(|_| AuthError::Hash)
}

/// Prefix of a hash taken over from Jellyfin (`$PBKDF2-SHA512$iterations=N$SALT$HASH`, hex).
const JELLYFIN_PREFIX: &str = "$PBKDF2-SHA512$";

/// The password hash is in the older format (taken over from Jellyfin) and should be recomputed after login
/// to argon2id.
pub fn needs_rehash(phc: &str) -> bool {
    phc.starts_with(JELLYFIN_PREFIX)
}

/// PBKDF2-HMAC-SHA512 from Jellyfin: users imported from Jellyfin log in with their password.
fn verify_jellyfin(password: &str, phc: &str) -> bool {
    use hmac::{Hmac, KeyInit, Mac};
    let Some(rest) = phc.strip_prefix(JELLYFIN_PREFIX) else {
        return false;
    };
    let mut parts = rest.split('$');
    let (Some(params), Some(salt), Some(hash), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    let iterations = params
        .strip_prefix("iterations=")
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| (1..=10_000_000).contains(n));
    let (Some(iterations), Some(salt), Some(expected)) =
        (iterations, hex::decode(salt).ok(), hex::decode(hash).ok())
    else {
        return false;
    };
    if expected.is_empty() {
        return false;
    }
    let Ok(prf) = Hmac::<sha2::Sha512>::new_from_slice(password.as_bytes()) else {
        return false;
    };
    let mut derived = Vec::with_capacity(expected.len());
    for block in 1u32.. {
        if derived.len() >= expected.len() {
            break;
        }
        let mut mac = prf.clone();
        mac.update(&salt);
        mac.update(&block.to_be_bytes());
        let mut u = mac.finalize().into_bytes();
        let mut t = u;
        for _ in 1..iterations {
            let mut mac = prf.clone();
            mac.update(&u);
            u = mac.finalize().into_bytes();
            t.iter_mut().zip(u.iter()).for_each(|(a, b)| *a ^= b);
        }
        derived.extend_from_slice(&t);
    }
    derived.truncate(expected.len());
    // constant-time comparison
    derived
        .iter()
        .zip(&expected)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

pub fn verify_password(password: &str, phc: &str) -> bool {
    if needs_rehash(phc) {
        return verify_jellyfin(password, phc);
    }
    PasswordHash::new(phc).ok().is_some_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claims {
    /// user_id
    pub sub: Uuid,
    /// device_id
    pub did: Uuid,
    /// Key of the user role at the moment of issue (permissions are computed on every request).
    pub role: String,
    pub iat: i64,
    pub exp: i64,
}

/// Issues an access token valid for `ttl`.
pub fn issue_access_token(
    key: &[u8],
    user_id: Uuid,
    device_id: Uuid,
    role: &str,
    now: OffsetDateTime,
    ttl: Duration,
) -> String {
    let claims = Claims {
        sub: user_id,
        did: device_id,
        role: role.to_owned(),
        iat: now.unix_timestamp(),
        exp: (now + ttl).unix_timestamp(),
    };
    jsonwebtoken::encode(
        &Header::new(Algorithm::HS256),
        &claims,
        &EncodingKey::from_secret(key),
    )
    .expect("HS256 encoding cannot fail")
}

pub fn verify_access_token(key: &[u8], token: &str) -> Result<Claims, AuthError> {
    let mut validation = Validation::new(Algorithm::HS256);
    validation.leeway = 5;
    validation.set_required_spec_claims(&["exp", "sub"]);
    jsonwebtoken::decode::<Claims>(token, &DecodingKey::from_secret(key), &validation)
        .map(|data| data.claims)
        .map_err(|err| match err.kind() {
            jsonwebtoken::errors::ErrorKind::ExpiredSignature => AuthError::Expired,
            _ => AuthError::InvalidToken,
        })
}

/// New opaque refresh token: (token for the client, sha256 for the DB).
pub fn new_refresh_token() -> (String, [u8; 32]) {
    let raw: [u8; 32] = rand::random();
    let token = b64(&raw);
    let hash = sha256(token.as_bytes());
    (token, hash)
}

/// New registration invitation code (URL-safe, 128 bits).
pub fn new_invite_code() -> String {
    let raw: [u8; 16] = rand::random();
    b64(&raw)
}

/// An invitation code of a sane shape (as [`new_invite_code`] creates it).
pub fn valid_invite_code(code: &str) -> bool {
    (16..=64).contains(&code.len())
        && code
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

pub fn refresh_token_hash(token: &str) -> [u8; 32] {
    sha256(token.as_bytes())
}

/// Pairing code alphabet without easily confused characters (0/O, 1/I).
const PAIRING_ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const PAIRING_CODE_LEN: usize = 6;

pub fn new_pairing_code() -> String {
    (0..PAIRING_CODE_LEN)
        .map(|_| PAIRING_ALPHABET[rand::random_range(0..PAIRING_ALPHABET.len())] as char)
        .collect()
}

/// Normalization of a code entered by the user (lowercase letters, spaces, hyphens).
pub fn normalize_pairing_code(input: &str) -> Option<String> {
    let code: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect();
    (code.len() == PAIRING_CODE_LEN && code.bytes().all(|b| PAIRING_ALPHABET.contains(&b)))
        .then_some(code)
}

/// Username: 3–64 characters, letters, digits, `.`, `_`, `-`.
pub fn validate_username(username: &str) -> Result<(), &'static str> {
    let len = username.chars().count();
    if !(3..=64).contains(&len) {
        return Err("username must be 3–64 characters");
    }
    if !username
        .chars()
        .all(|c| c.is_alphanumeric() || "._-".contains(c))
    {
        return Err("username may only contain letters, digits, dots, underscores and hyphens");
    }
    Ok(())
}

pub fn validate_password(password: &str) -> Result<(), &'static str> {
    if password.chars().count() < MIN_PASSWORD_LEN {
        return Err("password must be at least 8 characters");
    }
    if password.len() > 1024 {
        return Err("password is too long");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_roundtrip() {
        let hash = hash_password("správné heslo").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("správné heslo", &hash));
        assert!(!verify_password("špatné heslo", &hash));
        assert!(!verify_password("x", "not-a-hash"));
    }

    #[test]
    fn jellyfin_pbkdf2_hashes_verify() {
        // PBKDF2-HMAC-SHA512, 1000 iterations (hashlib.pbkdf2_hmac('sha512', b'heslo', b'sul', 1000))
        let phc = "$PBKDF2-SHA512$iterations=1000$73756C$16870F4A314C0A34811A896F1854ADE0B808E91BC3B802CD5F61994FBB024A2DF5160E1D9D48182276E36299062B2F7ED5D50824E6E021B30ED6C7EFC89E79D3";
        assert!(needs_rehash(phc));
        assert!(verify_password("heslo", phc));
        assert!(!verify_password("jiné", phc));
        assert!(!verify_password(
            "heslo",
            "$PBKDF2-SHA512$iterations=1000$zz$00"
        ));
        assert!(!needs_rehash(&hash_password("x").unwrap()));
    }

    #[test]
    fn access_token_roundtrip() {
        let key = [7u8; 32];
        let (uid, did) = (Uuid::now_v7(), Uuid::now_v7());
        let token = issue_access_token(
            &key,
            uid,
            did,
            "admin",
            OffsetDateTime::now_utc(),
            Duration::minutes(15),
        );
        let claims = verify_access_token(&key, &token).unwrap();
        assert_eq!(
            (claims.sub, claims.did, claims.role),
            (uid, did, "admin".to_owned())
        );
    }

    #[test]
    fn access_token_rejects_wrong_key_and_expiry() {
        let key = [7u8; 32];
        let id = Uuid::now_v7();
        let token = issue_access_token(
            &key,
            id,
            id,
            "user",
            OffsetDateTime::now_utc(),
            Duration::minutes(1),
        );
        assert!(matches!(
            verify_access_token(&[8u8; 32], &token),
            Err(AuthError::InvalidToken)
        ));

        let old = OffsetDateTime::now_utc() - Duration::hours(1);
        let expired = issue_access_token(&key, id, id, "user", old, Duration::minutes(15));
        assert!(matches!(
            verify_access_token(&key, &expired),
            Err(AuthError::Expired)
        ));
        assert!(matches!(
            verify_access_token(&key, "garbage"),
            Err(AuthError::InvalidToken)
        ));
    }

    #[test]
    fn refresh_token_hash_matches() {
        let (token, hash) = new_refresh_token();
        assert_eq!(token.len(), 43);
        assert_eq!(refresh_token_hash(&token), hash);
    }

    #[test]
    fn pairing_codes() {
        for _ in 0..100 {
            let code = new_pairing_code();
            assert_eq!(
                normalize_pairing_code(&code).as_deref(),
                Some(code.as_str())
            );
        }
        assert_eq!(normalize_pairing_code("k7q-2pm").as_deref(), Some("K7Q2PM"));
        assert_eq!(normalize_pairing_code("K7Q2P0"), None); // 0 is not in the alphabet
        assert_eq!(normalize_pairing_code("K7Q2P"), None);
    }

    #[test]
    fn username_rules() {
        assert!(validate_username("michal.s").is_ok());
        assert!(validate_username("Šárka").is_ok());
        assert!(validate_username("ab").is_err());
        assert!(validate_username("a b c").is_err());
    }
}
