//! Settings with hot reload: a snapshot in `ArcSwap`, changes validated by the registry,
//! secret values encrypted, every change audited (server specification 5.2.2).

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use arc_swap::ArcSwap;
use kinovna_domain::crypto::Keyring;
use kinovna_domain::settings::{SettingsRegistry, Snapshot};
use kinovna_extensions::host::SettingsView;
use kinovna_extensions::settings::ValidationError;
use serde_json::Value;
use sqlx::MySqlPool;
use time::OffsetDateTime;
use uuid::Uuid;

type Hook = Box<dyn Fn(&Snapshot) + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("invalid settings")]
    Invalid(Vec<ValidationError>),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Requested change: a new value, or a return to the default (`None`).
pub type Changes = BTreeMap<String, Option<Value>>;

pub struct SettingsService {
    /// Replaceable at runtime (a plugin adds or removes its own settings).
    registry: ArcSwap<SettingsRegistry>,
    current: ArcSwap<Snapshot>,
    hooks: RwLock<Vec<Hook>>,
    /// Writes are serialized so that the audit matches the order of changes.
    write: tokio::sync::Mutex<()>,
}

impl SettingsService {
    pub fn new(registry: Arc<SettingsRegistry>) -> Self {
        let empty = Snapshot::new(Arc::clone(&registry), BTreeMap::new());
        Self {
            registry: ArcSwap::new(registry),
            current: ArcSwap::from_pointee(empty),
            hooks: RwLock::default(),
            write: Default::default(),
        }
    }

    pub fn registry(&self) -> Arc<SettingsRegistry> {
        self.registry.load_full()
    }

    /// New registry (plugin installed, enabled, disabled) and reloading values from the DB.
    /// Values of removed keys stay in the DB in case of re-enabling.
    pub async fn set_registry(
        &self,
        registry: Arc<SettingsRegistry>,
        db: &MySqlPool,
        keyring: &Keyring,
    ) -> Result<(), SettingsError> {
        self.registry.store(registry);
        self.reload(db, keyring).await
    }

    /// Current snapshot. Components take it on every use.
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.current.load_full()
    }

    /// Registers a change reaction (e.g. the log level). Called immediately with the current state.
    pub fn on_change(&self, hook: impl Fn(&Snapshot) + Send + Sync + 'static) {
        hook(&self.snapshot());
        self.hooks.write().expect("hooks lock").push(Box::new(hook));
    }

    fn publish(&self, snapshot: Snapshot) {
        self.current.store(Arc::new(snapshot));
        let snapshot = self.snapshot();
        for hook in self.hooks.read().expect("hooks lock").iter() {
            hook(&snapshot);
        }
    }

    /// Loads settings from the DB. Unknown keys (e.g. after an extension is removed) and values
    /// that fail validation are ignored with a warning.
    pub async fn reload(&self, db: &MySqlPool, keyring: &Keyring) -> Result<(), SettingsError> {
        let rows = kinovna_db::settings::load_all(db).await?;
        let registry = self.registry();
        let mut stored = BTreeMap::new();
        for (key, value) in rows {
            let Some(def) = registry.get(&key) else {
                tracing::warn!(key, "ignoring unknown setting");
                continue;
            };
            let value = if def.secret {
                match value.as_str().map(|c| keyring.decrypt_str(c)) {
                    Some(Ok(plain)) => Value::String(plain),
                    _ => {
                        tracing::error!(key, "cannot decrypt secret setting");
                        continue;
                    }
                }
            } else {
                value
            };
            match def.validate(&value) {
                Ok(value) => {
                    stored.insert(key, value);
                }
                Err(err) => tracing::warn!(%err, "ignoring invalid stored setting"),
            }
        }
        self.publish(Snapshot::new(self.registry.load_full(), stored));
        Ok(())
    }

    /// Validates changes against the registry. Returns normalized values.
    pub fn validate(&self, changes: &Changes) -> Result<Changes, SettingsError> {
        let mut errors = Vec::new();
        let mut normalized = Changes::new();
        for (key, value) in changes {
            match value {
                None if self.registry().get(key).is_some() => {
                    normalized.insert(key.clone(), None);
                }
                None => errors.push(ValidationError {
                    key: key.clone(),
                    message: "unknown setting".into(),
                }),
                Some(value) => match self.registry().validate(key, value) {
                    Ok(v) => {
                        normalized.insert(key.clone(), Some(v));
                    }
                    Err(e) => errors.push(e),
                },
            }
        }
        if errors.is_empty() {
            Ok(normalized)
        } else {
            Err(SettingsError::Invalid(errors))
        }
    }

    /// Snapshot with unsaved changes (to verify settings before saving).
    pub fn preview(&self, changes: &Changes) -> Result<Snapshot, SettingsError> {
        let normalized = self.validate(changes)?;
        let snapshot = self.snapshot();
        let overrides = normalized
            .into_iter()
            .map(|(k, v)| {
                let value = v.unwrap_or_else(|| {
                    self.registry()
                        .get(&k)
                        .map(|d| d.default.clone())
                        .unwrap_or_default()
                });
                (k, value)
            })
            .collect();
        Ok(snapshot.with_overrides(overrides))
    }

    /// Saves changes in one transaction including the audit and swaps the snapshot.
    /// Returns the keys that actually changed.
    pub async fn update(
        &self,
        db: &MySqlPool,
        keyring: &Keyring,
        changes: &Changes,
        user_id: Option<Uuid>,
    ) -> Result<Vec<String>, SettingsError> {
        let normalized = self.validate(changes)?;
        let _guard = self.write.lock().await;
        let mut tx = db.begin().await?;
        let changed = apply_in_tx(
            &mut tx,
            &self.registry(),
            keyring,
            &self.snapshot(),
            &normalized,
            user_id,
        )
        .await?;
        tx.commit().await?;
        if !changed.is_empty() {
            let mut stored = self.snapshot().stored().clone();
            for key in &changed {
                match normalized.get(key).cloned().flatten() {
                    Some(v) => stored.insert(key.clone(), v),
                    None => stored.remove(key),
                };
            }
            self.publish(Snapshot::new(self.registry.load_full(), stored));
        }
        Ok(changed)
    }
}

/// Writes validated changes within an existing transaction (shared with the first-run wizard).
pub async fn apply_in_tx(
    tx: &mut sqlx::MySqlConnection,
    registry: &SettingsRegistry,
    keyring: &Keyring,
    current: &Snapshot,
    normalized: &Changes,
    user_id: Option<Uuid>,
) -> Result<Vec<String>, sqlx::Error> {
    let now = OffsetDateTime::now_utc();
    let mut changed = Vec::new();
    for (key, new) in normalized {
        let def = registry.get(key).expect("validated key");
        let old = current.stored().get(key);
        if old == new.as_ref() {
            continue;
        }
        match new {
            Some(value) => {
                let stored = if def.secret {
                    Value::String(keyring.encrypt_str(value.as_str().unwrap_or_default()))
                } else {
                    value.clone()
                };
                kinovna_db::settings::upsert(&mut *tx, key, &stored, user_id, now).await?;
            }
            None => kinovna_db::settings::delete(&mut *tx, key).await?,
        }
        // For secret keys, the audit records only that they changed.
        let (old_audit, new_audit) = if def.secret {
            (None, None)
        } else {
            (old, new.as_ref())
        };
        kinovna_db::settings::insert_audit(&mut *tx, key, old_audit, new_audit, user_id, now)
            .await?;
        changed.push(key.clone());
    }
    Ok(changed)
}

/// Live view of settings for extensions: every read sees the current snapshot.
pub struct LiveSettings(pub Arc<SettingsService>);

impl SettingsView for LiveSettings {
    fn get(&self, key: &str) -> Option<Value> {
        SettingsView::get(self.0.snapshot().as_ref(), key)
    }
}

/// Placeholder view for extensions created before the settings service (composition root).
#[derive(Default)]
pub struct DeferredSettings(std::sync::OnceLock<Arc<SettingsService>>);

impl DeferredSettings {
    pub fn set(&self, service: Arc<SettingsService>) {
        let _ = self.0.set(service);
    }
}

impl SettingsView for DeferredSettings {
    fn get(&self, key: &str) -> Option<Value> {
        let service = self.0.get()?;
        SettingsView::get(service.snapshot().as_ref(), key)
    }
}
