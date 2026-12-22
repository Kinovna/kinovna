//! MariaDB access: pool, migrations and queries.

use std::time::Duration;

use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions};
use sqlx::{ConnectOptions, Executor};

pub mod devices;
pub mod external_ids;
pub mod files;
pub mod impact;
pub mod invites;
pub mod items;
pub mod jobs;
pub mod lists;
pub mod media;
pub mod notifications;
pub mod pending;
pub mod people;
pub mod playback;
pub mod plugin_kv;
pub mod plugins;
pub mod profiles;
pub mod roles;
pub mod roots;
pub mod segments;
pub mod settings;
pub mod stats;
pub mod tasks;
pub mod transforms;
pub mod translations;
pub mod user_settings;
pub mod users;
pub mod visibility;

pub use sqlx::migrate::MigrateError;
pub use sqlx::{MySqlPool, Transaction};

/// Is the error a unique key violation?
pub fn is_unique_violation(err: &sqlx::Error) -> bool {
    err.as_database_error()
        .is_some_and(|e| e.kind() == sqlx::error::ErrorKind::UniqueViolation)
}

/// Migrations bundled into the binary (`server/migrations`).
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("../../migrations");

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("invalid database url: {0}")]
    InvalidUrl(#[source] sqlx::Error),
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error(transparent)]
    Migrate(#[from] MigrateError),
}

/// Opens the pool. Every connection runs in UTC.
pub async fn connect(url: &str) -> Result<MySqlPool, DbError> {
    let options: MySqlConnectOptions = url.parse().map_err(DbError::InvalidUrl)?;
    let options = options
        .charset("utf8mb4")
        .log_slow_statements(tracing::log::LevelFilter::Warn, Duration::from_secs(1));

    let pool = MySqlPoolOptions::new()
        .max_connections(16)
        .acquire_timeout(Duration::from_secs(10))
        .after_connect(|conn, _meta| {
            Box::pin(async move {
                conn.execute("SET time_zone = '+00:00'").await?;
                Ok(())
            })
        })
        .connect_with(options)
        .await?;
    Ok(pool)
}

/// Runs pending migrations.
pub async fn migrate(pool: &MySqlPool) -> Result<(), DbError> {
    MIGRATOR.run(pool).await?;
    Ok(())
}

/// Verifies DB availability and returns the server version.
pub async fn ping(pool: &MySqlPool) -> Result<String, DbError> {
    let (version,): (String,) = sqlx::query_as("SELECT VERSION()").fetch_one(pool).await?;
    Ok(version)
}
