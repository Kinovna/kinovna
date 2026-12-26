//! MariaDB access: pool, migrations and queries.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::mysql::{MySqlConnectOptions, MySqlPoolOptions, MySqlSslMode};
use sqlx::{ConnectOptions, Connection, Executor};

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

/// Where MariaDB on this machine listens (RHEL/Rocky, Debian/Ubuntu).
const LOCAL_SOCKETS: [&str; 2] = ["/var/lib/mysql/mysql.sock", "/run/mysqld/mysqld.sock"];

/// Socket of a local MariaDB to use instead of TCP: the address is this machine on the default port (another
/// port is another server or a tunnel) and does not name a socket itself.
fn local_socket(options: &MySqlConnectOptions, sockets: &[&str]) -> Option<PathBuf> {
    let local = matches!(
        options.get_host(),
        "localhost" | "127.0.0.1" | "::1" | "[::1]"
    );
    if !cfg!(unix) || !local || options.get_port() != 3306 || options.get_socket().is_some() {
        return None;
    }
    sockets
        .iter()
        .map(Path::new)
        .find(|p| p.exists())
        .map(Path::to_owned)
}

/// Connects to a local MariaDB through its socket. sqlx does not set `TCP_NODELAY`: over TCP a statement
/// evicted from the full statement cache is closed by a packet without a response and the next query then
/// waits 40 ms for the delayed ACK. Queries with `IN (…)` lists of varying length evict all the time, so a
/// library page spent 300 ms just waiting. The socket has no such delay and needs no TLS either.
async fn prefer_socket(options: MySqlConnectOptions) -> MySqlConnectOptions {
    let Some(socket) = local_socket(&options, &LOCAL_SOCKETS) else {
        return options;
    };
    let via_socket = options
        .clone()
        .socket(&socket)
        .ssl_mode(MySqlSslMode::Disabled);
    match via_socket.connect().await {
        Ok(conn) => {
            let _ = conn.close().await;
            tracing::info!(socket = %socket.display(), "database connected through the local socket");
            via_socket
        }
        Err(err) => {
            tracing::warn!(socket = %socket.display(), %err, "database socket unavailable, using TCP");
            options
        }
    }
}

/// Opens the pool. Every connection runs in UTC.
pub async fn connect(url: &str) -> Result<MySqlPool, DbError> {
    let options: MySqlConnectOptions = url.parse().map_err(DbError::InvalidUrl)?;
    let options = options
        .charset("utf8mb4")
        .log_slow_statements(tracing::log::LevelFilter::Warn, Duration::from_secs(1));
    let options = prefer_socket(options).await;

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn socket_only_for_the_local_default_server() {
        // any existing path stands in for the socket
        let found = |url: &str| local_socket(&url.parse().unwrap(), &["/nonexistent.sock", "/"]);
        assert_eq!(found("mysql://k:p@127.0.0.1:3306/k"), Some("/".into()));
        assert_eq!(found("mysql://k:p@localhost/k"), Some("/".into()));
        // another port (tunnel, test server), another machine, a socket chosen in the address
        assert_eq!(found("mysql://k:p@127.0.0.1:3311/k"), None);
        assert_eq!(found("mysql://k:p@db.example.com/k"), None);
        assert_eq!(found("mysql://k:p@localhost/k?socket=/tmp/my.sock"), None);
        let none = local_socket(
            &"mysql://k:p@localhost/k".parse().unwrap(),
            &["/nonexistent"],
        );
        assert_eq!(none, None);
    }
}
