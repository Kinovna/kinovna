//! Plugin pages and the host API for files on the File manager plugin: a role-based menu,
//! UI files behind a signed path (isolated frame), calls via the bridge and file operations.

mod common;

use axum::http::{Method, StatusCode};
use common::plugins::plugin_package_with_ui;
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

const INDEX: &str = "<!doctype html><title>Správce</title><script src=\"assets/app.js\"></script>";

async fn install(app: &TestApp, admin: &str) {
    let package = plugin_package_with_ui(
        "filemanager",
        &[
            ("index.html", INDEX),
            ("assets/app.js", "console.log('fm')"),
        ],
    );
    let res = app
        .send_bytes(
            Method::POST,
            "/api/v1/admin/plugins/upload",
            admin,
            "application/zip",
            package,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["running"], true, "{}", res.raw);
}

async fn root(app: &TestApp, admin: &str, name: &str, writable: bool) -> String {
    let dir = app.dir.path().join("media").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    let res = app
        .post(
            "/api/v1/admin/roots",
            Some(admin),
            json!({ "name": name, "path": dir.to_string_lossy(), "writable": writable }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    res.body["id"].as_str().unwrap().to_owned()
}

/// Plugin call via the bridge (like PluginFrame in the web).
async fn call(app: &TestApp, token: &str, method: &str, params: Value) -> common::Response {
    app.post(
        "/api/v1/plugin-pages/filemanager/files/call",
        Some(token),
        json!({ "method": method, "params": params }),
    )
    .await
}

fn names(entries: &Value) -> Vec<&str> {
    entries
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn file_manager_pages_and_files(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    install(&app, &admin).await;
    let downloads = root(&app, &admin, "Downloads", true).await;
    let library = root(&app, &admin, "Library", false).await;
    let dl_dir = app.dir.path().join("media").join("Downloads");
    std::fs::write(dl_dir.join("notes.txt"), "ahoj").unwrap();
    std::fs::create_dir(dl_dir.join("Stare")).unwrap();
    std::fs::write(dl_dir.join(".hidden"), "x").unwrap();

    // 1. menu: a plugin page with a signed UI address
    let pages = app.get("/api/v1/plugin-pages", Some(&admin)).await;
    assert_eq!(pages.status, StatusCode::OK, "{}", pages.raw);
    let page = &pages.body[0];
    assert_eq!(page["plugin_id"], "filemanager");
    assert_eq!(page["id"], "files");
    // menu section: Extensions (default), not Administration
    assert_eq!(page["area"], "extensions");
    assert_eq!(page["order"], 0);
    assert_eq!(page["admin"], false);
    let url = page["url"].as_str().unwrap().to_owned();
    assert!(url.starts_with("/api/v1/plugin-ui/filemanager/"), "{url}");
    assert!(url.ends_with("/index.html"), "{url}");

    // 2. UI files: an isolated frame (CSP sandbox), relative files with the same signature
    let (status, headers, body) = app.raw(Method::GET, &url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(String::from_utf8(body).unwrap(), INDEX);
    let csp = headers["content-security-policy"].to_str().unwrap();
    assert!(csp.starts_with("sandbox allow-scripts"), "{csp}");
    assert!(csp.contains("connect-src 'none'"), "{csp}");
    assert!(
        headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let asset = url.replace("index.html", "assets/app.js");
    let (status, headers, _) = app.raw(Method::GET, &asset, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    // nothing without a valid signature
    let (status, _, _) = app
        .raw(
            Method::GET,
            "/api/v1/plugin-ui/filemanager/x.1.y/index.html",
            &[],
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let forged = url.replacen("/filemanager/", "/jiny-plugin/", 1);
    let (status, _, _) = app.raw(Method::GET, &forged, &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 3. browsing: roots and folder content (folders first, hidden files not)
    let roots = call(&app, &admin, "roots", json!({})).await;
    assert_eq!(roots.status, StatusCode::OK, "{}", roots.raw);
    assert_eq!(roots.body.as_array().unwrap().len(), 2);
    let list = call(
        &app,
        &admin,
        "list",
        json!({ "root_id": downloads, "path": "" }),
    )
    .await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.raw);
    assert_eq!(names(&list.body), vec!["Stare", "notes.txt"]);
    assert_eq!(list.body[1]["size"], 4);
    // search in subfolders (part of a name, case-insensitive)
    std::fs::write(dl_dir.join("Stare").join("Hledany.Film.mkv"), "x").unwrap();
    let found = call(
        &app,
        &admin,
        "search",
        json!({ "root_id": downloads, "path": "", "query": "hledany" }),
    )
    .await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.raw);
    assert_eq!(found.body["entries"][0]["path"], "Stare/Hledany.Film.mkv");
    assert_eq!(found.body["truncated"], false);
    std::fs::remove_file(dl_dir.join("Stare").join("Hledany.Film.mkv")).unwrap();
    // preview: file content (base64, the start up to the limit)
    let read = call(
        &app,
        &admin,
        "read",
        json!({ "root_id": downloads, "path": "notes.txt", "max_bytes": 2 }),
    )
    .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.raw);
    assert_eq!(read.body["data_base64"], "YWg=");
    assert_eq!(read.body["size"], 4);
    assert_eq!(read.body["truncated"], true);
    // editor: saving text (UTF-8), the file is overwritten entirely
    let saved = call(
        &app,
        &admin,
        "write",
        json!({ "root_id": downloads, "path": "notes.txt", "text": "čau světe" }),
    )
    .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.raw);
    assert_eq!(
        std::fs::read_to_string(dl_dir.join("notes.txt")).unwrap(),
        "čau světe"
    );
    let file_count = std::fs::read_dir(&dl_dir).unwrap().count();
    assert_eq!(file_count, 3, "no leftover temporary file");
    // writing to read-only storage is not possible
    std::fs::write(app.dir.path().join("media/Library/info.nfo"), "x").unwrap();
    let denied = call(
        &app,
        &admin,
        "write",
        json!({ "root_id": library, "path": "info.nfo", "text": "y" }),
    )
    .await;
    assert_ne!(denied.status, StatusCode::OK, "{}", denied.raw);
    std::fs::remove_file(app.dir.path().join("media/Library/info.nfo")).unwrap();
    // a path out of the root does not pass
    let escape = call(
        &app,
        &admin,
        "list",
        json!({ "root_id": downloads, "path": "../Library" }),
    )
    .await;
    assert_eq!(escape.status, StatusCode::BAD_REQUEST, "{}", escape.raw);

    // 4. changes: a new folder, move, deletion
    let res = call(
        &app,
        &admin,
        "mkdir",
        json!({ "root_id": downloads, "path": "Filmy" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["dir"], true);
    let res = call(
        &app,
        &admin,
        "move",
        json!({ "from": { "root_id": downloads, "path": "notes.txt" },
                "to": { "root_id": downloads, "path": "Filmy/poznamky.txt" } }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["entry"]["path"], "Filmy/poznamky.txt");
    assert!(dl_dir.join("Filmy").join("poznamky.txt").is_file());
    // the target already exists
    let res = call(
        &app,
        &admin,
        "move",
        json!({ "from": { "root_id": downloads, "path": "Stare" },
                "to": { "root_id": downloads, "path": "Filmy" } }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.raw);
    // read-only storage
    let res = call(
        &app,
        &admin,
        "mkdir",
        json!({ "root_id": library, "path": "Nova" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);
    let res = call(
        &app,
        &admin,
        "delete",
        json!({ "root_id": downloads, "path": "Filmy", "recursive": true }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(!dl_dir.join("Filmy").exists());

    // 5. role: browsing only without change permissions, nothing without the plugin permission
    let res = app
        .post(
            "/api/v1/admin/roles",
            Some(&admin),
            json!({ "name": "Prohlizec", "permissions": ["plugin.filemanager.use"] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let viewer_tokens = app.create_user(&admin, "prohlizec").await;
    let viewer = token(&viewer_tokens, "access_token");
    let viewer_id = viewer_tokens["user"]["id"].as_str().unwrap().to_owned();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{viewer_id}"),
            Some(&admin),
            Some(json!({ "role": "prohlizec" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let pages = app.get("/api/v1/plugin-pages", Some(&viewer)).await.body;
    assert_eq!(pages.as_array().unwrap().len(), 1);
    let viewer_url = pages[0]["url"].as_str().unwrap().to_owned();
    let (status, _, _) = app.raw(Method::GET, &viewer_url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    let list = call(&app, &viewer, "list", json!({ "root_id": downloads })).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.raw);
    let res = call(
        &app,
        &viewer,
        "mkdir",
        json!({ "root_id": downloads, "path": "X" }),
    )
    .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);

    let res = app
        .post(
            "/api/v1/admin/roles",
            Some(&admin),
            json!({ "name": "Bez pluginu", "permissions": [] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{viewer_id}"),
            Some(&admin),
            Some(json!({ "role": "bez-pluginu" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let pages = app.get("/api/v1/plugin-pages", Some(&viewer)).await.body;
    assert_eq!(pages, json!([]));
    let res = call(&app, &viewer, "roots", json!({})).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);
    // a previously issued UI address stops being valid after the permission is removed (the role is verified again)
    let (status, _, _) = app.raw(Method::GET, &viewer_url, &[]).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// A library file: cannot be deleted, a move propagates to the title version.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn moving_library_file_updates_the_version(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    install(&app, &admin).await;
    let downloads = root(&app, &admin, "Downloads", true).await;
    let dl_dir = app.dir.path().join("media").join("Downloads");
    std::fs::create_dir(dl_dir.join("Novy")).unwrap();
    generate_mkv(&dl_dir.join("Novy").join("Film.2020.mkv"));

    // media preview: tracks with languages and subtitles
    let media = call(
        &app,
        &admin,
        "media",
        json!({ "root_id": downloads, "path": "Novy/Film.2020.mkv" }),
    )
    .await;
    assert_eq!(media.status, StatusCode::OK, "{}", media.raw);
    let kinds: Vec<&str> = media.body["streams"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, vec!["video", "audio", "audio", "subtitle"]);
    assert_eq!(media.body["streams"][1]["language"], "cze");
    assert_eq!(media.body["streams"][1]["channels"], 6);
    assert_eq!(media.body["container"], "mkv");

    let item = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Film" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let previews = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(&admin),
            json!({ "sources": [{ "type": "local", "root_id": downloads, "rel_path": "Novy/Film.2020.mkv" }] }),
        )
        .await;
    let res = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/commit"),
            Some(&admin),
            json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"] }] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);

    // the listing shows which title the file belongs to
    let list = call(
        &app,
        &admin,
        "list",
        json!({ "root_id": downloads, "path": "Novy" }),
    )
    .await;
    assert_eq!(
        list.body[0]["library"]["item_id"],
        json!(item),
        "{}",
        list.raw
    );
    assert_eq!(list.body[0]["library"]["title"], "Film");

    // cannot be deleted (not even a whole folder)
    let res = call(
        &app,
        &admin,
        "delete",
        json!({ "root_id": downloads, "path": "Novy", "recursive": true }),
    )
    .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.raw);
    assert!(dl_dir.join("Novy").join("Film.2020.mkv").is_file());

    // renaming a folder: the title version points to the new path and playback works
    let res = call(
        &app,
        &admin,
        "move",
        json!({ "from": { "root_id": downloads, "path": "Novy" },
                "to": { "root_id": downloads, "path": "Film (2020)" } }),
    )
    .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let detail = app
        .get(&format!("/api/v1/items/{item}"), Some(&admin))
        .await
        .body;
    assert_eq!(
        detail["versions"][0]["source"]["rel_path"],
        "Film (2020)/Film.2020.mkv"
    );
    let plan = app
        .post(
            "/api/v1/playback/plan",
            Some(&admin),
            json!({ "media_item_id": item }),
        )
        .await;
    assert_eq!(plan.status, StatusCode::OK, "{}", plan.raw);
    let stream = plan.body["url"].as_str().unwrap().to_owned();
    if plan.body["method"] == "direct" {
        let (status, _, _) = app
            .raw(Method::GET, &stream, &[("range", "bytes=0-99")])
            .await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
    }
}

/// Upload (the plugin opens it, data in parts directly to the server) and bulk operations.
#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn upload_in_chunks_and_bulk_operations(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    install(&app, &admin).await;
    let downloads = root(&app, &admin, "Downloads", true).await;
    let archive = root(&app, &admin, "Archive", true).await;
    let library = root(&app, &admin, "Library", false).await;
    let dl_dir = app.dir.path().join("media").join("Downloads");

    // uploading a folder: missing subfolders are created, the temporary file is hidden
    let open = call(
        &app,
        &admin,
        "upload",
        json!({ "root_id": downloads, "path": "Serial/S01/e01.txt", "size": 10 }),
    )
    .await;
    assert_eq!(open.status, StatusCode::OK, "{}", open.raw);
    assert_eq!(open.body["path"], "Serial/S01/e01.txt");
    let id = open.body["id"].as_str().unwrap().to_owned();
    let uri = format!("/api/v1/uploads/{id}");
    let list = call(
        &app,
        &admin,
        "list",
        json!({ "root_id": downloads, "path": "Serial/S01" }),
    )
    .await;
    assert_eq!(list.body, json!([]), "{}", list.raw);
    // a second upload of the same target is not possible
    let again = call(
        &app,
        &admin,
        "upload",
        json!({ "root_id": downloads, "path": "Serial/S01/e01.txt", "size": 10 }),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "{}", again.raw);

    let put = |offset: u64, data: &'static [u8]| {
        let uri = format!("{uri}?offset={offset}");
        let app = &app;
        let admin = admin.clone();
        async move {
            app.send_bytes(
                Method::PUT,
                &uri,
                &admin,
                "application/octet-stream",
                data.to_vec(),
            )
            .await
        }
    };
    let res = put(0, b"hello").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["received"], 5);
    assert_eq!(res.body["done"], false);
    // a mismatched offset: the server says where to continue
    let res = put(2, b"xx").await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.raw);
    let status = app.get(&uri, Some(&admin)).await;
    assert_eq!(status.body["received"], 5, "{}", status.raw);
    // more data than announced is not allowed
    let res = put(5, b"world!!").await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.raw);
    let res = put(5, b"world").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["done"], true);
    assert_eq!(
        std::fs::read_to_string(dl_dir.join("Serial/S01/e01.txt")).unwrap(),
        "helloworld"
    );
    assert!(!dl_dir.join("Serial/S01/.e01.txt.kinovna-upload").exists());
    // a finished upload no longer exists
    assert_eq!(
        app.get(&uri, Some(&admin)).await.status,
        StatusCode::NOT_FOUND
    );

    // an existing target and read-only storage not
    for (root_id, path) in [(&downloads, "Serial/S01/e01.txt"), (&library, "a.txt")] {
        let res = call(
            &app,
            &admin,
            "upload",
            json!({ "root_id": root_id, "path": path, "size": 1 }),
        )
        .await;
        assert!(res.status.is_client_error(), "{path}: {}", res.raw);
    }
    // cancellation deletes the temporary file
    let open = call(
        &app,
        &admin,
        "upload",
        json!({ "root_id": downloads, "path": "zrusit.bin", "size": 3 }),
    )
    .await;
    let cancel_uri = format!("/api/v1/uploads/{}", open.body["id"].as_str().unwrap());
    assert!(dl_dir.join(".zrusit.bin.kinovna-upload").exists());
    let (status, _, _) = app
        .raw(
            Method::DELETE,
            &cancel_uri,
            &[("authorization", &format!("Bearer {admin}"))],
        )
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(!dl_dir.join(".zrusit.bin.kinovna-upload").exists());

    // bulk move within a root (immediate) and deletion; a missing item is only reported
    std::fs::write(dl_dir.join("a.txt"), "a").unwrap();
    std::fs::write(dl_dir.join("b.txt"), "b").unwrap();
    std::fs::create_dir(dl_dir.join("Cil")).unwrap();
    let moved = call(
        &app,
        &admin,
        "move_many",
        json!({ "root_id": downloads, "paths": ["a.txt", "b.txt", "chybi.txt"], "to": { "root_id": downloads, "path": "Cil" } }),
    )
    .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.raw);
    assert_eq!(moved.body["done"], json!(["a.txt", "b.txt"]));
    assert_eq!(moved.body["failed"][0]["path"], "chybi.txt");
    assert!(dl_dir.join("Cil/a.txt").exists() && dl_dir.join("Cil/b.txt").exists());
    // between roots in the background
    let moved = call(
        &app,
        &admin,
        "move_many",
        json!({ "root_id": downloads, "paths": ["Cil/a.txt"], "to": { "root_id": archive, "path": "" } }),
    )
    .await;
    assert_eq!(
        moved.body["operations"].as_array().unwrap().len(),
        1,
        "{}",
        moved.raw
    );
    let deleted = call(
        &app,
        &admin,
        "delete_many",
        json!({ "root_id": downloads, "paths": ["Serial", "Cil/b.txt"] }),
    )
    .await;
    assert_eq!(deleted.status, StatusCode::OK, "{}", deleted.raw);
    assert_eq!(deleted.body["done"], json!(["Serial", "Cil/b.txt"]));
    assert!(!dl_dir.join("Serial").exists());
}
