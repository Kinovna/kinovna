//! Plugin test helpers: building and packaging a plugin from sources in the plugin repos, waiting for
//! requests to the mock service and running a job.
//!
//! Plugin sources are in separate repos (e.g. `kinovna-plugins`). They are looked up in
//! `KINOVNA_PLUGIN_REPOS` (paths separated by `;`), otherwise in the plugin repos checked out next
//! to the server (folders `../plugins*`).

use std::path::PathBuf;
use std::time::Duration;

use axum::http::StatusCode;
use kinovna_plugins::package::{self, PackageManifest};
use serde_json::{Value, json};
use wiremock::{MockServer, Request};

use super::TestApp;

/// Plugin repo containing the plugin `name` (`<repo>/plugins/<name>/kinovna-plugin.json`).
pub fn plugin_repo(name: &str) -> Option<PathBuf> {
    let server = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repos: Vec<PathBuf> = match std::env::var("KINOVNA_PLUGIN_REPOS") {
        Ok(list) => list
            .split(';')
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .collect(),
        Err(_) => std::fs::read_dir(server.join(".."))
            .map(|dir| {
                let mut repos: Vec<PathBuf> = dir
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("plugins"))
                    .map(|e| e.path())
                    .collect();
                repos.sort();
                repos
            })
            .unwrap_or_default(),
    };
    repos.into_iter().find(|repo| {
        repo.join("plugins")
            .join(name)
            .join("kinovna-plugin.json")
            .is_file()
    })
}

/// Plugin package `name` built for this platform.
pub fn plugin_package(name: &str) -> Vec<u8> {
    plugin_package_with_ui(name, &[])
}

/// Plugin package including the web UI of pages (`ui/<path>` → content), independent of the UI build.
pub fn plugin_package_with_ui(name: &str, ui: &[(&str, &str)]) -> Vec<u8> {
    let root = plugin_repo(name).unwrap_or_else(|| {
        panic!("sources of plugin {name} not found: clone the plugins repo next to the server, or set KINOVNA_PLUGIN_REPOS")
    });
    let crate_name = format!("kinovna-plugin-{name}");
    let status = std::process::Command::new(env!("CARGO"))
        .args(["build", "-q", "-p", &crate_name])
        .current_dir(&root)
        .env_remove("CARGO_TARGET_DIR")
        .status()
        .expect("cargo build");
    assert!(status.success(), "plugin build failed");
    let exe = root
        .join("target")
        .join("debug")
        .join(format!("{crate_name}{}", std::env::consts::EXE_SUFFIX));
    let mut manifest: PackageManifest = serde_json::from_str(
        &std::fs::read_to_string(root.join(format!("plugins/{name}/kinovna-plugin.json"))).unwrap(),
    )
    .unwrap();
    let (os, arch) = package::platform();
    manifest.os = os.into();
    manifest.arch = arch.into();
    manifest.executable.push_str(std::env::consts::EXE_SUFFIX);
    let dir = tempfile::tempdir().unwrap();
    for (rel, content) in ui {
        let path = dir.path().join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let files = package::ui_files(dir.path()).unwrap();
    let extra: Vec<(&str, &std::path::Path)> = files
        .iter()
        .map(|(n, p)| (n.as_str(), p.as_path()))
        .collect();
    package::build(&manifest, &exe, &extra).unwrap()
}

/// Requests to a path and method (the plugin works asynchronously, so it waits a moment).
pub async fn requests(server: &MockServer, verb: &str, route: &str, at_least: usize) -> Vec<Value> {
    let matching = |all: Vec<Request>| -> Vec<Value> {
        all.into_iter()
            .filter(|r| r.method.as_str() == verb && r.url.path() == route)
            .map(|r| serde_json::from_slice(&r.body).unwrap_or(Value::Null))
            .collect()
    };
    for _ in 0..100 {
        let found = matching(server.received_requests().await.unwrap());
        if found.len() >= at_least {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    matching(server.received_requests().await.unwrap())
}

/// Runs a job and waits for its result (`last_run`).
pub async fn run_task(app: &TestApp, admin: &str, id: &str) -> Value {
    let res = app
        .post(
            &format!("/api/v1/admin/tasks/{id}/run"),
            Some(admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::ACCEPTED, "{}", res.raw);
    for _ in 0..600 {
        let list = app.get("/api/v1/admin/tasks", Some(admin)).await.body;
        if let Some(t) = list.as_array().unwrap().iter().find(|t| t["id"] == id)
            && t["running"].is_null()
            && !t["last_run"].is_null()
        {
            return t["last_run"].clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("task {id} did not finish");
}
