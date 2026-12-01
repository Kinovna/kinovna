//! Roles and permissions: custom roles, immediate effect of changes, built-in roles, the last
//! administrator, list sharing and permission validation.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

async fn status(
    app: &TestApp,
    method: Method,
    uri: &str,
    tok: &str,
    body: Option<Value>,
) -> StatusCode {
    app.call(method, uri, Some(tok), body).await.status
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn custom_roles_and_permissions(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin_tokens = app.setup_admin().await;
    let admin = token(&admin_tokens, "access_token");
    let admin_id = admin_tokens["user"]["id"].as_str().unwrap().to_owned();
    let editor_tokens = app.create_user(&admin, "editor").await;
    let editor = token(&editor_tokens, "access_token");
    let editor_id = editor_tokens["user"]["id"].as_str().unwrap().to_owned();

    // catalog and built-in roles
    let catalog = app
        .get("/api/v1/admin/permissions", Some(&admin))
        .await
        .body;
    let keys: Vec<&str> = catalog
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["key"].as_str().unwrap())
        .collect();
    assert!(
        keys.contains(&"library.add") && keys.contains(&"roles.manage"),
        "{keys:?}"
    );
    let roles = app.get("/api/v1/admin/roles", Some(&admin)).await.body;
    assert_eq!(roles[0]["key"], "admin");
    assert_eq!(roles[0]["permissions"], json!(["*"]));
    assert_eq!(roles[1]["key"], "user");
    assert_eq!(roles[1]["user_count"], 1);

    // a regular user must not enter administration
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/roles", &editor, None).await,
        StatusCode::FORBIDDEN
    );
    let new_item = json!({ "kind": "movie", "title": "Alien" });
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/admin/items",
            &editor,
            Some(new_item.clone())
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // custom role: the key from the name (without diacritics)
    let res = app
        .post(
            "/api/v1/admin/roles",
            Some(&admin),
            json!({ "name": "Správce knihovny", "description": "Přidává tituly",
                    "permissions": ["library.add", "plugin.*.use", "library.add"] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["key"], "spravce-knihovny");
    assert_eq!(
        res.body["permissions"],
        json!(["library.add", "plugin.*.use"])
    );

    // role assignment applies immediately, even with an existing token
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{editor_id}"),
            Some(&admin),
            Some(json!({ "role": "spravce-knihovny" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["role"], "spravce-knihovny");
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/admin/items",
            &editor,
            Some(new_item.clone())
        )
        .await,
        StatusCode::CREATED
    );
    // they see roots (adding files), must not manage them; settings not at all
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/roots", &editor, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/admin/roots",
            &editor,
            Some(json!({ "name": "x", "path": "x" }))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/settings", &editor, None).await,
        StatusCode::FORBIDDEN
    );
    let me = app.get("/api/v1/me", Some(&editor)).await.body;
    assert_eq!(me["role_name"], "Správce knihovny");
    assert_eq!(me["permissions"], json!(["library.add"]), "{me}");
    let me = app.get("/api/v1/me", Some(&admin)).await.body;
    assert!(me["permissions"].as_array().unwrap().len() >= 24, "{me}");

    // a role permission change applies immediately
    let res = app
        .call(
            Method::PATCH,
            "/api/v1/admin/roles/spravce-knihovny",
            Some(&admin),
            Some(json!({ "permissions": [] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/admin/items",
            &editor,
            Some(new_item)
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // built-in roles and a role with users cannot be deleted, the administrator cannot be changed
    for (method, uri, body, expected) in [
        (
            Method::DELETE,
            "/api/v1/admin/roles/user",
            None,
            StatusCode::CONFLICT,
        ),
        (
            Method::DELETE,
            "/api/v1/admin/roles/admin",
            None,
            StatusCode::CONFLICT,
        ),
        (
            Method::DELETE,
            "/api/v1/admin/roles/spravce-knihovny",
            None,
            StatusCode::CONFLICT,
        ),
        (
            Method::PATCH,
            "/api/v1/admin/roles/admin",
            Some(json!({ "permissions": [] })),
            StatusCode::CONFLICT,
        ),
        (
            Method::DELETE,
            "/api/v1/admin/roles/nope",
            None,
            StatusCode::NOT_FOUND,
        ),
    ] {
        assert_eq!(
            status(&app, method, uri, &admin, body).await,
            expected,
            "{uri}"
        );
    }

    // invalid permissions and a nonexistent role
    for permissions in [json!(["*"]), json!(["library.*"]), json!(["nonsense"])] {
        let res = app
            .post(
                "/api/v1/admin/roles",
                Some(&admin),
                json!({ "name": "Špatná", "permissions": permissions }),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    }
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{editor_id}"),
            Some(&admin),
            Some(json!({ "role": "neexistuje" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);

    // the last administrator stays
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{admin_id}"),
            Some(&admin),
            Some(json!({ "role": "user" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.raw);

    // after reassigning the user the role can be deleted
    app.call(
        Method::PATCH,
        &format!("/api/v1/admin/users/{editor_id}"),
        Some(&admin),
        Some(json!({ "role": "user" })),
    )
    .await;
    assert_eq!(
        status(
            &app,
            Method::DELETE,
            "/api/v1/admin/roles/spravce-knihovny",
            &admin,
            None
        )
        .await,
        StatusCode::NO_CONTENT
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn list_sharing_needs_permission(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let user = token(&app.create_user(&admin, "divak").await, "access_token");

    // the default role user may share
    let res = app
        .post(
            "/api/v1/me/lists",
            Some(&user),
            json!({ "name": "Večery", "visibility": "shared" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    let list = res.body["id"].as_str().unwrap().to_owned();

    // without lists.share: cannot share, can unshare, a private list yes
    let res = app
        .call(
            Method::PATCH,
            "/api/v1/admin/roles/user",
            Some(&admin),
            Some(json!({ "permissions": ["playback.download", "lists.create"] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let shares = format!("/api/v1/lists/{list}/shares");
    assert_eq!(
        status(
            &app,
            Method::PUT,
            &shares,
            &user,
            Some(json!({ "shares": [], "everyone": "shared_edit" }))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(
            &app,
            Method::PUT,
            &shares,
            &user,
            Some(json!({ "shares": [], "everyone": "private" }))
        )
        .await,
        StatusCode::OK
    );
    let res = app
        .post("/api/v1/me/lists", Some(&user), json!({ "name": "Moje" }))
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn fine_grained_permissions(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let tokens = app.create_user(&admin, "spravce").await;
    let user = token(&tokens, "access_token");
    let user_id = tokens["user"]["id"].as_str().unwrap().to_owned();
    let role = |permissions: Value| {
        let app = &app;
        let admin = admin.clone();
        async move {
            let res = app
                .call(
                    Method::PATCH,
                    "/api/v1/admin/roles/user",
                    Some(&admin),
                    Some(json!({ "permissions": permissions })),
                )
                .await;
            assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
        }
    };

    // default user: pairing, password and lists allowed
    let password =
        json!({ "current_password": "heslo-uzivatele", "new_password": "nove-heslo-123" });
    assert_eq!(
        status(
            &app,
            Method::PUT,
            "/api/v1/me/password",
            &user,
            Some(password.clone())
        )
        .await,
        StatusCode::NO_CONTENT,
        "own password may be changed"
    );
    // without user permissions: none of that
    role(json!([])).await;
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/me/lists",
            &user,
            Some(json!({ "name": "x" }))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/auth/pair/approve",
            &user,
            Some(json!({ "code": "ABCD-1234" }))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(
            &app,
            Method::PUT,
            "/api/v1/me/password",
            &user,
            Some(password)
        )
        .await,
        StatusCode::FORBIDDEN
    );
    // favorites work even without the right to create lists
    let movie = app
        .post(
            "/api/v1/admin/items",
            Some(&admin),
            json!({ "kind": "movie", "title": "Alien" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        status(
            &app,
            Method::PUT,
            &format!("/api/v1/items/{movie}/favorite"),
            &user,
            None
        )
        .await,
        StatusCode::NO_CONTENT
    );

    // may add, not delete; the jobs overview yes, scheduling no
    role(json!(["library.add", "tasks.run"])).await;
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/admin/items",
            &user,
            Some(json!({ "kind": "movie", "title": "Blade" }))
        )
        .await,
        StatusCode::CREATED
    );
    assert_eq!(
        status(
            &app,
            Method::DELETE,
            &format!("/api/v1/admin/items/{movie}"),
            &user,
            None
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(
            &app,
            Method::PATCH,
            &format!("/api/v1/admin/items/{movie}"),
            &user,
            Some(json!({ "title": "X" }))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/tasks", &user, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(
            &app,
            Method::PUT,
            "/api/v1/admin/tasks/library.check_media/schedule",
            &user,
            Some(json!({ "schedule": "" }))
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // plugin manager: settings only for plugin groups, server settings not
    role(json!(["plugins.configure"])).await;
    let settings = app.get("/api/v1/admin/settings", Some(&user)).await;
    assert_eq!(settings.status, StatusCode::OK, "{}", settings.raw);
    assert!(
        settings.body["groups"]
            .as_array()
            .unwrap()
            .iter()
            .all(|g| g["id"].as_str().unwrap().starts_with("plugin")),
        "{}",
        settings.raw
    );
    assert_eq!(
        status(
            &app,
            Method::PUT,
            "/api/v1/admin/settings",
            &user,
            Some(json!({ "values": { "general.server_name": "X" } }))
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(
            &app,
            Method::POST,
            "/api/v1/admin/plugins/inspect",
            &user,
            None
        )
        .await,
        StatusCode::FORBIDDEN
    );

    // roles yes, users not; devices of all only with devices.manage
    role(json!(["roles.manage"])).await;
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/roles", &user, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/users", &user, None).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/devices", &user, None).await,
        StatusCode::FORBIDDEN
    );
    role(json!(["devices.manage", "system.logs"])).await;
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/devices", &user, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/system/logs", &user, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/system/info", &user, None).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/overview", &user, None).await,
        StatusCode::FORBIDDEN
    );
    // Overview separately, without system information
    role(json!(["system.overview"])).await;
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/overview", &user, None).await,
        StatusCode::OK
    );
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/system/info", &user, None).await,
        StatusCode::FORBIDDEN
    );
    // an earlier role with system information still sees the Overview
    role(json!(["system.info"])).await;
    assert_eq!(
        status(&app, Method::GET, "/api/v1/admin/overview", &user, None).await,
        StatusCode::OK
    );
    let _ = user_id;
}
