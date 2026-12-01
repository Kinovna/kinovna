//! Server secret keys in `data_dir/secrets.json` (permissions 600). They are not shown in the UI,
//! they can only be rotated (server specification 5.2.1).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arc_swap::ArcSwap;
use kinovna_domain::crypto::{AesKey, Keyring, b64, b64_decode, random_key};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

const FILE_NAME: &str = "secrets.json";
const FORMAT_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum SecretsError {
    #[error("cannot read or write {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is corrupted: {1}")]
    Corrupted(PathBuf, String),
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredKey {
    id: String,
    key: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct SecretsFile {
    version: u32,
    jwt: String,
    hmac: String,
    /// The first key is active, the others are kept only during rotation.
    aes: Vec<StoredKey>,
}

/// Loaded keys ready for use.
pub struct Secrets {
    file: SecretsFile,
    jwt: Vec<u8>,
    hmac: Vec<u8>,
    keyring: Keyring,
}

impl Secrets {
    fn from_file(file: SecretsFile, path: &Path) -> Result<Self, SecretsError> {
        let corrupted = |what: &str| SecretsError::Corrupted(path.to_owned(), what.to_owned());
        let decode = |s: &str, what: &str| {
            b64_decode(s)
                .filter(|k| k.len() == 32)
                .ok_or_else(|| corrupted(what))
        };
        if file.aes.is_empty() {
            return Err(corrupted("no AES key"));
        }
        let keys = file
            .aes
            .iter()
            .map(|k| {
                AesKey::new(k.id.clone(), &decode(&k.key, "aes")?).map_err(|_| corrupted("aes"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            jwt: decode(&file.jwt, "jwt")?,
            hmac: decode(&file.hmac, "hmac")?,
            keyring: Keyring::new(keys),
            file,
        })
    }

    pub fn jwt_key(&self) -> &[u8] {
        &self.jwt
    }

    pub fn hmac_key(&self) -> &[u8] {
        &self.hmac
    }

    pub fn keyring(&self) -> &Keyring {
        &self.keyring
    }
}

fn new_aes_key() -> StoredKey {
    StoredKey {
        id: format!("k{}", OffsetDateTime::now_utc().unix_timestamp()),
        key: b64(&random_key()),
    }
}

pub struct SecretsManager {
    path: PathBuf,
    current: ArcSwap<Secrets>,
    /// Rotations must not overlap.
    rotation: tokio::sync::Mutex<()>,
}

impl SecretsManager {
    /// Loads `secrets.json`, or generates it on first start.
    pub fn load_or_create(data_dir: &Path) -> Result<Self, SecretsError> {
        let path = data_dir.join(FILE_NAME);
        let file = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<SecretsFile>(&bytes)
                .map_err(|e| SecretsError::Corrupted(path.clone(), e.to_string()))?,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let file = SecretsFile {
                    version: FORMAT_VERSION,
                    jwt: b64(&random_key()),
                    hmac: b64(&random_key()),
                    aes: vec![new_aes_key()],
                };
                write_file(&path, &file)?;
                tracing::info!(path = %path.display(), "generated new secrets");
                file
            }
            Err(source) => return Err(SecretsError::Io { path, source }),
        };
        let secrets = Secrets::from_file(file, &path)?;
        Ok(Self {
            path,
            current: ArcSwap::from_pointee(secrets),
            rotation: Default::default(),
        })
    }

    pub fn current(&self) -> Arc<Secrets> {
        self.current.load_full()
    }

    pub async fn lock_rotation(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.rotation.lock().await
    }

    fn store(&self, file: SecretsFile) -> Result<(), SecretsError> {
        let secrets = Secrets::from_file(file, &self.path)?;
        write_file(&self.path, &secrets.file)?;
        self.current.store(Arc::new(secrets));
        Ok(())
    }

    pub fn rotate_jwt(&self) -> Result<(), SecretsError> {
        let mut file = self.current().file.clone();
        file.jwt = b64(&random_key());
        self.store(file)
    }

    pub fn rotate_hmac(&self) -> Result<(), SecretsError> {
        let mut file = self.current().file.clone();
        file.hmac = b64(&random_key());
        self.store(file)
    }

    /// AES rotation phase 1: a new active key, the old ones stay for decryption.
    pub fn begin_aes_rotation(&self) -> Result<(), SecretsError> {
        let mut file = self.current().file.clone();
        let mut key = new_aes_key();
        while file.aes.iter().any(|k| k.id == key.id) {
            key.id.push('x');
        }
        file.aes.insert(0, key);
        self.store(file)
    }

    /// AES rotation phase 2 (after re-encrypting all values): removes the old keys.
    pub fn finish_aes_rotation(&self) -> Result<(), SecretsError> {
        let mut file = self.current().file.clone();
        file.aes.truncate(1);
        self.store(file)
    }
}

/// Atomic write: a temporary file with permissions 600 and a rename.
fn write_file(path: &Path, file: &SecretsFile) -> Result<(), SecretsError> {
    let io = |source| SecretsError::Io {
        path: path.to_owned(),
        source,
    };
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(file).expect("secrets serialize");
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut f = options.open(&tmp).map_err(io)?;
        f.write_all(&data).map_err(io)?;
        f.sync_all().map_err(io)?;
    }
    std::fs::rename(&tmp, path).map_err(io)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_once_and_reloaded() {
        let dir = tempfile::tempdir().unwrap();
        let first = SecretsManager::load_or_create(dir.path()).unwrap();
        let enc = first.current().keyring().encrypt_str("x");
        let second = SecretsManager::load_or_create(dir.path()).unwrap();
        assert_eq!(first.current().jwt_key(), second.current().jwt_key());
        assert_eq!(second.current().keyring().decrypt_str(&enc).unwrap(), "x");
    }

    #[test]
    fn aes_rotation_keeps_old_key_until_finished() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SecretsManager::load_or_create(dir.path()).unwrap();
        let old = manager.current().keyring().encrypt_str("hodnota");
        manager.begin_aes_rotation().unwrap();
        let ring = manager.current().keyring().clone();
        assert_eq!(ring.decrypt_str(&old).unwrap(), "hodnota");
        let new = ring.encrypt_str("hodnota");
        manager.finish_aes_rotation().unwrap();
        let reloaded = SecretsManager::load_or_create(dir.path()).unwrap();
        assert!(reloaded.current().keyring().decrypt_str(&old).is_err());
        assert_eq!(
            reloaded.current().keyring().decrypt_str(&new).unwrap(),
            "hodnota"
        );
    }

    #[test]
    fn jwt_rotation_changes_key() {
        let dir = tempfile::tempdir().unwrap();
        let manager = SecretsManager::load_or_create(dir.path()).unwrap();
        let before = manager.current().jwt_key().to_vec();
        manager.rotate_jwt().unwrap();
        assert_ne!(before, manager.current().jwt_key());
    }

    #[cfg(unix)]
    #[test]
    fn file_has_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        SecretsManager::load_or_create(dir.path()).unwrap();
        let mode = std::fs::metadata(dir.path().join(FILE_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
