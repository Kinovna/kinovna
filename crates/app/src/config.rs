//! Bootstrap configuration (specification 5.2.1): only what the server cannot start without.
//! Everything else is set from the admin UI (settings registry in the DB).
//!
//! Source order: defaults → `config.toml` (path from `KINOVNA_CONFIG`, otherwise
//! `./config.toml` if it exists) → `KINOVNA_*` environment variables.

use std::net::SocketAddr;
use std::path::PathBuf;

use figment::Figment;
use figment::providers::{Env, Format, Serialized, Toml};
use serde::{Deserialize, Serialize};

pub const ENV_PREFIX: &str = "KINOVNA_";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bootstrap {
    /// Address and port of the HTTP server.
    pub bind: SocketAddr,
    /// Internal source endpoint for ffmpeg, ffprobe and MediaInfo. Loopback only.
    pub internal_bind: SocketAddr,
    /// MariaDB connection (`mysql://user:pass@host:port/db`).
    pub database_url: String,
    /// Images, sidecars, HLS sessions, secret keys.
    pub data_dir: PathBuf,
    /// Highest directory under which storage roots can be picked in the UI.
    pub media_base: PathBuf,
    /// Log level at startup (`tracing` filter).
    pub log: String,
}

impl Default for Bootstrap {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], 8096)),
            internal_bind: SocketAddr::from(([127, 0, 0, 1], 8097)),
            database_url: String::new(),
            data_dir: PathBuf::from("/var/lib/kinovna"),
            media_base: PathBuf::from("/mnt"),
            log: "info".to_owned(),
        }
    }
}

impl Bootstrap {
    pub fn load() -> Result<Self, Box<figment::Error>> {
        let file = std::env::var(format!("{ENV_PREFIX}CONFIG"))
            .unwrap_or_else(|_| "config.toml".to_owned());
        Self::from_figment(
            Figment::from(Serialized::defaults(Self::default()))
                .merge(Toml::file(file))
                .merge(Env::prefixed(ENV_PREFIX)),
        )
    }

    fn from_figment(figment: Figment) -> Result<Self, Box<figment::Error>> {
        let config: Self = figment.extract().map_err(Box::new)?;
        if config.database_url.trim().is_empty() {
            return Err(Box::new(figment::Error::from(format!(
                "{ENV_PREFIX}DATABASE_URL is required"
            ))));
        }
        if !config.internal_bind.ip().is_loopback() {
            return Err(Box::new(figment::Error::from(format!(
                "{ENV_PREFIX}INTERNAL_BIND must be a loopback address"
            ))));
        }
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> Figment {
        Figment::from(Serialized::defaults(Bootstrap::default()))
    }

    #[test]
    fn database_url_is_required() {
        let err = Bootstrap::from_figment(defaults()).unwrap_err();
        assert!(err.to_string().contains("DATABASE_URL"));
    }

    #[test]
    fn internal_bind_must_be_loopback() {
        let figment = defaults().merge(Toml::string(
            r#"
            database_url = "mysql://u:p@localhost/kinovna"
            internal_bind = "0.0.0.0:8097"
            "#,
        ));
        assert!(
            Bootstrap::from_figment(figment)
                .unwrap_err()
                .to_string()
                .contains("loopback")
        );
    }

    #[test]
    fn values_override_defaults() {
        let figment = defaults().merge(Toml::string(
            r#"
            database_url = "mysql://u:p@localhost/kinovna"
            bind = "127.0.0.1:9000"
            "#,
        ));
        let config = Bootstrap::from_figment(figment).unwrap();
        assert_eq!(config.bind.port(), 9000);
        assert_eq!(config.log, "info");
        assert_eq!(config.data_dir, PathBuf::from("/var/lib/kinovna"));
    }
}
