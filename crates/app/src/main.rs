mod config;
mod web;

use std::sync::Arc;

use anyhow::Context;
use kinovna_api::services::secrets::SecretsManager;
use kinovna_api::services::settings::{DeferredSettings, SettingsService};
use kinovna_api::services::telemetry::Telemetry;
use kinovna_api::{AppState, CoreConfig, StateParts};
use kinovna_builtin_parser::DefaultNameParser;
use kinovna_builtin_sources::{HttpSource, LocalSource};
use kinovna_builtin_tmdb::{DEFAULT_BASE_URL, TmdbProvider};
use kinovna_builtin_transforms::{XorHeader, XorHeaderPadded};
use kinovna_domain::settings::{SettingsRegistry, keys};
use kinovna_extensions::ExtensionRegistry;
use tokio::net::TcpListener;

use crate::config::Bootstrap;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // `kinovna plugin-pack <manifest.json> <executable> [out-dir]` packs a plugin for this platform
    // (including the `ui/` folder next to the manifest, if the plugin has pages)
    if std::env::args().nth(1).as_deref() == Some("plugin-pack") {
        return plugin_pack();
    }
    // `kinovna plugin-catalog <index.json> <package.zip> <url> [--notes <text>]` writes the package
    // into the catalog index (plugin publishing)
    if std::env::args().nth(1).as_deref() == Some("plugin-catalog") {
        return plugin_catalog();
    }
    // `kinovna hash-password <password>` prints an argon2 hash (manual user creation via SQL).
    if std::env::args().nth(1).as_deref() == Some("hash-password") {
        let password = std::env::args()
            .nth(2)
            .context("usage: kinovna hash-password <password>")?;
        kinovna_domain::auth::validate_password(&password).map_err(anyhow::Error::msg)?;
        println!("{}", kinovna_domain::auth::hash_password(&password)?);
        return Ok(());
    }
    // `kinovna openapi` prints the OpenAPI specification (for openapi/openapi.json and client generation).
    if std::env::args().nth(1).as_deref() == Some("openapi") {
        println!("{}", serde_json::to_string_pretty(&kinovna_api::openapi())?);
        return Ok(());
    }

    // Local development: `.env` in the working directory. In production it is the systemd EnvironmentFile.
    let _ = dotenvy::dotenv();
    let config = Bootstrap::load().context("invalid bootstrap configuration")?;
    let telemetry = Telemetry::init(&config.log);

    tracing::info!(version = env!("CARGO_PKG_VERSION"), bind = %config.bind, "starting kinovna");

    std::fs::create_dir_all(&config.data_dir)
        .with_context(|| format!("cannot create data dir {}", config.data_dir.display()))?;
    let secrets =
        Arc::new(SecretsManager::load_or_create(&config.data_dir).context("cannot load secrets")?);

    let db = kinovna_db::connect(&config.database_url)
        .await
        .context("cannot connect to database")?;
    kinovna_db::migrate(&db)
        .await
        .context("database migration failed")?;
    tracing::info!("database migrations applied");

    // Composition root: the only place that knows the concrete extension implementations.
    let live_settings = Arc::new(DeferredSettings::default());
    let extensions = Arc::new(
        ExtensionRegistry::builder()
            .metadata(Arc::new(TmdbProvider::new(
                live_settings.clone(),
                DEFAULT_BASE_URL,
            )))
            .source(Arc::new(LocalSource))
            .source(Arc::new(HttpSource::new(live_settings.clone())))
            .parser(Arc::new(DefaultNameParser))
            .transform(Arc::new(XorHeader))
            .transform(Arc::new(XorHeaderPadded))
            .build(),
    );
    let settings = Arc::new(SettingsService::new(Arc::new(SettingsRegistry::new(
        &extensions.settings(),
    ))));
    live_settings.set(Arc::clone(&settings));
    settings
        .reload(&db, secrets.current().keyring())
        .await
        .context("cannot load settings")?;

    // The log level from the UI takes precedence over the bootstrap value.
    let bootstrap_log = config.log.clone();
    let log_control = Arc::clone(&telemetry);
    settings.on_change(move |s| {
        let level = if s.is_stored(keys::LOG_LEVEL) {
            s.str(keys::LOG_LEVEL)
        } else {
            bootstrap_log.clone()
        };
        log_control.set_filter(&level);
    });

    let state = AppState::new(StateParts {
        db: db.clone(),
        config: CoreConfig {
            data_dir: config.data_dir.clone(),
            media_base: config.media_base.clone(),
            internal_addr: config.internal_bind,
        },
        settings,
        secrets,
        extensions,
        telemetry,
    });
    kinovna_api::services::tasks::spawn_schedulers(state.clone());
    kinovna_api::services::hls::spawn_reaper(state.clone());
    kinovna_api::services::jobs::spawn_workers(state.clone());
    kinovna_api::services::watcher::start(&state);
    kinovna_api::services::plugins::start(&state);
    // one-off: subtitles downloaded earlier next to the video (Files, Jellyfin, muxing)
    {
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(err) =
                kinovna_api::services::subtitles::relocate_server_subtitles(&state).await
            {
                tracing::warn!(error = %err, "moving subtitles next to videos failed");
            }
        });
    }
    let hls_state = state.clone();
    let internal = kinovna_api::internal_router(state.clone());
    // API + web UI (SPA fallback)
    let app = kinovna_api::compression::compress(kinovna_api::router(state).fallback(web::serve));

    let internal_listener = TcpListener::bind(config.internal_bind)
        .await
        .with_context(|| format!("cannot bind internal endpoint {}", config.internal_bind))?;
    tracing::info!(addr = %config.internal_bind, "internal source endpoint listening");
    tokio::spawn(async move {
        if let Err(err) = axum::serve(internal_listener, internal).await {
            tracing::error!(error = %err, "internal endpoint failed");
        }
    });

    let listener = TcpListener::bind(config.bind)
        .await
        .with_context(|| format!("cannot bind {}", config.bind))?;
    tracing::info!(addr = %listener.local_addr()?, "listening");

    // Graceful shutdown waits for open connections, but live events (SSE) and streams never
    // end on their own: without a limit the server hung until systemd killed it (30 s of downtime on every deployment).
    let (stopping, mut stopped) = tokio::sync::watch::channel(false);
    let app = app.into_make_service_with_connect_info::<std::net::SocketAddr>();
    let server = axum::serve(listener, app).with_graceful_shutdown(async move {
        shutdown_signal().await;
        let _ = stopping.send(true);
    });
    tokio::select! {
        result = async { server.await } => result.context("server error")?,
        _ = async {
            let _ = stopped.wait_for(|stop| *stop).await;
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        } => tracing::warn!("open connections did not close within 5 s, shutting down anyway"),
    }
    // ffmpeg processes of HLS sessions must not outlive the server
    hls_state.hls().shutdown().await;
    kinovna_api::services::plugins::shutdown(&hls_state).await;

    db.close().await;
    tracing::info!("shutdown complete");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(error = %err, "cannot install SIGTERM handler");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received");
}

/// Writes a package into the catalog's `index.json` (creating it if missing): version and platform
/// from the package manifest, SHA-256 from the file, `url` absolute or relative to the index.
fn plugin_catalog() -> anyhow::Result<()> {
    use kinovna_plugins::catalog::{self, CatalogIndex};
    use kinovna_plugins::package;
    const USAGE: &str =
        "usage: kinovna plugin-catalog <index.json> <package.zip> <url> [--notes <text>]";
    let mut args: Vec<String> = std::env::args().skip(2).collect();
    let notes = match args.iter().position(|a| a == "--notes") {
        Some(i) => {
            let value = args.get(i + 1).cloned().context(USAGE)?;
            args.drain(i..=i + 1);
            Some(value)
        }
        None => None,
    };
    let (Some(index_path), Some(zip), Some(url)) = (args.first(), args.get(1), args.get(2)) else {
        anyhow::bail!(USAGE);
    };
    let bytes = std::fs::read(zip)?;
    let manifest = package::inspect_manifest(&bytes)?;
    let mut index: CatalogIndex = match std::fs::read_to_string(index_path) {
        Ok(text) => serde_json::from_str(&text)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => CatalogIndex {
            name: "Kinovna plugins".into(),
            plugins: Vec::new(),
        },
        Err(e) => return Err(e.into()),
    };
    let sha256 = package::sha256_hex(&bytes);
    catalog::add_package(&mut index, &manifest, url, &sha256, notes.as_deref());
    std::fs::write(
        index_path,
        serde_json::to_string_pretty(&index)?
            + "
",
    )?;
    println!(
        "{} {} {}/{} → {index_path}",
        manifest.id, manifest.version, manifest.os, manifest.arch
    );
    Ok(())
}

/// Packs a plugin (like a Terraform provider): `kinovna-plugin-<id>_<version>_<os>_<arch>.zip`
/// and prints the SHA-256 for the catalog. The platform is filled in from this machine, or from
/// `--target <os>/<arch>` for a cross-built binary.
fn plugin_pack() -> anyhow::Result<()> {
    use kinovna_plugins::package::{self, PackageManifest};
    const USAGE: &str = "usage: kinovna plugin-pack [--target <os>/<arch>] <kinovna-plugin.json> <executable> [out-dir]";
    let mut args: Vec<String> = std::env::args().skip(2).collect();
    // cross build: the binary's platform instead of this machine's platform
    let target = match args.iter().position(|a| a == "--target") {
        Some(i) => {
            let value = args.get(i + 1).cloned().context(USAGE)?;
            args.drain(i..=i + 1);
            let (os, arch) = value.split_once('/').context(USAGE)?;
            Some((os.to_owned(), arch.to_owned()))
        }
        None => None,
    };
    let (Some(manifest), Some(executable)) = (args.first(), args.get(1)) else {
        anyhow::bail!(USAGE);
    };
    let out_dir = std::path::PathBuf::from(args.get(2).map_or("dist", String::as_str));
    let mut m: PackageManifest = serde_json::from_str(&std::fs::read_to_string(manifest)?)?;
    let (os, arch) = target.unwrap_or_else(|| {
        let (os, arch) = package::platform();
        (os.to_owned(), arch.to_owned())
    });
    m.os = os.clone();
    m.arch = arch.clone();
    if os == "windows" && !m.executable.ends_with(".exe") {
        m.executable.push_str(".exe");
    }
    // web UI of the plugin pages: the `ui/` folder next to the manifest (finished build)
    let ui_dir = std::path::Path::new(manifest)
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join(package::UI_DIR);
    let ui = package::ui_files(&ui_dir)?;
    let extra: Vec<(&str, &std::path::Path)> = ui
        .iter()
        .map(|(name, path)| (name.as_str(), path.as_path()))
        .collect();
    let bytes = package::build(&m, std::path::Path::new(executable), &extra)?;
    // validation via the same path as at install time (the platform may differ from this machine's)
    package::inspect_manifest(&bytes)?;
    std::fs::create_dir_all(&out_dir)?;
    let name = format!("kinovna-plugin-{}_{}_{os}_{arch}.zip", m.id, m.version);
    let path = out_dir.join(&name);
    std::fs::write(&path, &bytes)?;
    println!("{}", path.display());
    println!("sha256 {}", package::sha256_hex(&bytes));
    Ok(())
}
