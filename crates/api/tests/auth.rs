//! Integration tests of the wizard, sign-in, token refresh and pairing (S2).

mod common;

use axum::http::StatusCode;
use common::{ADMIN_PASSWORD, TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn setup_runs_once(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    assert_eq!(
        app.get("/api/v1/setup", None).await.body["needs_setup"],
        true
    );

    let tokens = app.setup_admin().await;
    assert_eq!(tokens["user"]["role"], "admin");
    assert_eq!(tokens["token_type"], "Bearer");

    let status = app.get("/api/v1/setup", None).await.body;
    assert_eq!(status["needs_setup"], false);
    assert_eq!(status["server_name"], "Testovací kino");

    let again = app
        .post(
            "/api/v1/setup",
            None,
            json!({
                "admin": { "username": "druhy", "password": "dalsi-heslo-123" },
                "device": { "name": "x", "platform": "web" },
                "server_name": "x",
            }),
        )
        .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    // Verifying settings through the wizard no longer works.
    let test = app
        .post("/api/v1/setup/test/metadata", None, json!({ "values": {} }))
        .await;
    assert_eq!(test.status, StatusCode::CONFLICT);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn setup_validates_input_and_root(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let outside = app.dir.path().to_string_lossy().into_owned();
    let res = app
        .post(
            "/api/v1/setup",
            None,
            json!({
                "admin": { "username": "a", "password": "kratke" },
                "device": { "name": "x", "platform": "web" },
                "server_name": "Kino",
            }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(res.body["errors"][0]["field"], "username");

    let res = app
        .post(
            "/api/v1/setup",
            None,
            json!({
                "admin": { "username": "admin", "password": ADMIN_PASSWORD },
                "device": { "name": "x", "platform": "web" },
                "server_name": "Kino",
                "root": { "name": "Mimo", "path": outside },
            }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    assert_eq!(res.body["errors"][0]["field"], "root.path");
    // Nothing was saved.
    assert_eq!(
        app.get("/api/v1/setup", None).await.body["needs_setup"],
        true
    );

    let media = app.dir.path().join("media").to_string_lossy().into_owned();
    let res = app
        .post(
            "/api/v1/setup",
            None,
            json!({
                "admin": { "username": "admin", "password": ADMIN_PASSWORD },
                "device": { "name": "x", "platform": "web" },
                "server_name": "Kino",
                "root": { "name": "Filmy", "path": media },
            }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let roots: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM storage_roots")
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert_eq!(roots, 1);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn setup_wizard_can_test_token_before_saving(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let bad = app
        .post(
            "/api/v1/setup/test/metadata",
            None,
            json!({ "values": { "tmdb.token": "spatny" } }),
        )
        .await;
    assert_eq!(bad.status, StatusCode::OK);
    assert_eq!(bad.body["ok"], false);
    let good = app
        .post(
            "/api/v1/setup/test/metadata",
            None,
            json!({ "values": { "tmdb.token": common::GOOD_TOKEN } }),
        )
        .await;
    assert_eq!(good.body["ok"], true, "{}", good.raw);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn login_rejects_bad_credentials(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    app.setup_admin().await;
    for (user, pass) in [("admin", "spatne-heslo"), ("nikdo", ADMIN_PASSWORD)] {
        let res = app.login(user, pass).await;
        assert_eq!(res.status, StatusCode::UNAUTHORIZED);
        assert_eq!(res.body["code"], "invalid_credentials");
    }
    let ok = app.login("admin", ADMIN_PASSWORD).await;
    assert_eq!(ok.status, StatusCode::OK);
    let me = app
        .get("/api/v1/me", Some(&token(&ok.body, "access_token")))
        .await;
    assert_eq!(me.body["user"]["username"], "admin");
    assert_eq!(me.body["device_id"], ok.body["device_id"]);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn refresh_rotates_and_detects_reuse(pool: MySqlPool) {
    let app = TestApp::new(pool.clone()).await;
    let first = app.setup_admin().await;
    let r1 = token(&first, "refresh_token");

    let second = app
        .post("/api/v1/auth/refresh", None, json!({ "refresh_token": r1 }))
        .await;
    assert_eq!(second.status, StatusCode::OK, "{}", second.raw);
    let r2 = token(&second.body, "refresh_token");
    assert_ne!(r1, r2);
    assert_eq!(second.body["device_id"], first["device_id"]);

    // A concurrent refresh (a second window with the same token right after) does not sign the device out.
    let concurrent = app
        .post("/api/v1/auth/refresh", None, json!({ "refresh_token": r1 }))
        .await;
    assert_eq!(concurrent.status, StatusCode::OK, "{}", concurrent.raw);
    assert_eq!(concurrent.body["device_id"], first["device_id"]);

    // Later, reusing the old token signs out the whole device.
    sqlx::query("UPDATE refresh_tokens SET revoked_at = revoked_at - INTERVAL 1 MINUTE WHERE revoked_at IS NOT NULL")
        .execute(&pool)
        .await
        .unwrap();
    let reuse = app
        .post("/api/v1/auth/refresh", None, json!({ "refresh_token": r1 }))
        .await;
    assert_eq!(reuse.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reuse.body["code"], "refresh_token_reused");

    let after = app
        .post("/api/v1/auth/refresh", None, json!({ "refresh_token": r2 }))
        .await;
    assert_eq!(after.status, StatusCode::UNAUTHORIZED);
    assert_eq!(after.body["code"], "refresh_token_reused");
    let parallel = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&concurrent.body, "refresh_token") }),
        )
        .await;
    assert_eq!(parallel.status, StatusCode::UNAUTHORIZED);

    // Another device of the same user stays signed in.
    let other = app.login("admin", ADMIN_PASSWORD).await;
    let refreshed = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&other.body, "refresh_token") }),
        )
        .await;
    assert_eq!(refreshed.status, StatusCode::OK);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn refresh_records_app_version(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let first = app.setup_admin().await;
    let refreshed = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&first, "refresh_token"), "app_version": "0.1.16" }),
        )
        .await;
    assert_eq!(refreshed.status, StatusCode::OK, "{}", refreshed.raw);
    let access = token(&refreshed.body, "access_token");
    let devices = app.get("/api/v1/devices", Some(&access)).await;
    let current = devices
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["current"] == true)
        .unwrap();
    assert_eq!(current["app_version"], "0.1.16");

    // a nonsensical version is not saved
    let again = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&refreshed.body, "refresh_token"), "app_version": "<script>" }),
        )
        .await;
    assert_eq!(again.status, StatusCode::OK);
    let devices = app
        .get("/api/v1/devices", Some(&token(&again.body, "access_token")))
        .await;
    let current = devices
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["current"] == true)
        .unwrap();
    assert_eq!(current["app_version"], "0.1.16");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn logout_revokes_device(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let tokens = app.setup_admin().await;
    let res = app
        .post(
            "/api/v1/auth/logout",
            Some(&token(&tokens, "access_token")),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let refresh = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&tokens, "refresh_token") }),
        )
        .await;
    assert_eq!(refresh.status, StatusCode::UNAUTHORIZED);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn pairing_flow(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = app.setup_admin().await;
    let user = app
        .create_user(&token(&admin, "access_token"), "petra")
        .await;

    let start = app
        .post(
            "/api/v1/auth/pair/start",
            None,
            json!({ "device_name": "Obývák LG", "platform": "webos" }),
        )
        .await;
    assert_eq!(start.status, StatusCode::OK, "{}", start.raw);
    let code = token(&start.body, "code");
    assert_eq!(code.len(), 6);

    let pending = app
        .post("/api/v1/auth/pair/poll", None, json!({ "code": code }))
        .await;
    assert_eq!(pending.body, json!({ "status": "pending" }));

    // The user enters the code in lowercase with a dash.
    let typed = format!("{}-{}", &code[..3], &code[3..]).to_lowercase();
    let approve = app
        .post(
            "/api/v1/auth/pair/approve",
            Some(&token(&user, "access_token")),
            json!({ "code": typed }),
        )
        .await;
    assert_eq!(approve.status, StatusCode::NO_CONTENT, "{}", approve.raw);
    let twice = app
        .post(
            "/api/v1/auth/pair/approve",
            Some(&token(&user, "access_token")),
            json!({ "code": code }),
        )
        .await;
    assert_eq!(twice.status, StatusCode::CONFLICT);

    let approved = app
        .post("/api/v1/auth/pair/poll", None, json!({ "code": code }))
        .await;
    assert_eq!(approved.body["status"], "approved", "{}", approved.raw);
    assert_eq!(approved.body["user"]["username"], "petra");
    // tokens are next to `status` (discriminator for client generators)
    assert!(
        approved.body["access_token"].is_string(),
        "{}",
        approved.raw
    );
    assert!(approved.body["refresh_token"].is_string());

    let devices = app
        .get(
            "/api/v1/devices",
            Some(&token(&approved.body, "access_token")),
        )
        .await;
    let tv = devices
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["current"] == true)
        .unwrap();
    assert_eq!(tv["name"], "Obývák LG");
    assert_eq!(tv["platform"], "webos");

    // A lost response: a repeated request issues new tokens for the same device, the earlier ones are invalid.
    let again = app
        .post("/api/v1/auth/pair/poll", None, json!({ "code": code }))
        .await;
    assert_eq!(again.body["status"], "approved", "{}", again.raw);
    assert_eq!(again.body["device_id"], approved.body["device_id"]);
    let old = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&approved.body, "refresh_token") }),
        )
        .await;
    assert_eq!(old.status, StatusCode::UNAUTHORIZED);
    // the old token is deleted, not invalidated: using it does not sign out the TV
    let new = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&again.body, "refresh_token") }),
        )
        .await;
    assert_eq!(new.status, StatusCode::OK, "{}", new.raw);
    let tvs = app
        .get("/api/v1/devices", Some(&token(&new.body, "access_token")))
        .await;
    assert_eq!(
        tvs.body.as_array().unwrap().len(),
        2,
        "petra's login + one TV: {}",
        tvs.raw
    );

    // After the retry window the code expires.
    expire(&app, &code).await;
    let gone = app
        .post("/api/v1/auth/pair/poll", None, json!({ "code": code }))
        .await;
    assert_eq!(gone.status, StatusCode::GONE);
    let gone = app
        .post("/api/v1/auth/pair/poll", None, json!({ "code": code }))
        .await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
}

/// Moves the code's expiry into the past (expiration without waiting).
async fn expire(app: &TestApp, code: &str) {
    set_expiry(app, code, -1).await;
}

async fn set_expiry(app: &TestApp, code: &str, seconds: i64) {
    sqlx::query("UPDATE pairing_codes SET expires_at = NOW(6) + INTERVAL ? SECOND WHERE code = ?")
        .bind(seconds)
        .bind(code)
        .execute(app.state.db())
        .await
        .unwrap();
}

async fn set_user_permissions(app: &TestApp, admin: &str, permissions: Value) {
    let res = app
        .call(
            axum::http::Method::PATCH,
            "/api/v1/admin/roles/user",
            Some(admin),
            Some(json!({ "permissions": permissions })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
}

async fn pair_start(app: &TestApp) -> String {
    let start = app
        .post(
            "/api/v1/auth/pair/start",
            None,
            json!({ "device_name": "Ložnice", "platform": "androidtv" }),
        )
        .await;
    assert_eq!(start.status, StatusCode::OK, "{}", start.raw);
    token(&start.body, "code")
}

async fn approve(app: &TestApp, access: &str, code: &str) -> common::Response {
    app.post(
        "/api/v1/auth/pair/approve",
        Some(access),
        json!({ "code": code }),
    )
    .await
}

async fn poll(app: &TestApp, code: &str) -> common::Response {
    app.post("/api/v1/auth/pair/poll", None, json!({ "code": code }))
        .await
}

async fn device_count(app: &TestApp, access: &str) -> usize {
    app.get("/api/v1/devices", Some(access))
        .await
        .body
        .as_array()
        .unwrap()
        .len()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn pairing_edge_cases(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = app.setup_admin().await;
    let admin_token = token(&admin, "access_token");
    let user = app.create_user(&admin_token, "petra").await;
    let me = token(&user, "access_token");

    // invalid and nonexistent codes
    for bad in ["", "ABC", "ABCDEFG", "ABCD0O", "ÁBCDEF"] {
        assert_eq!(
            approve(&app, &me, bad).await.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
        assert_eq!(
            poll(&app, bad).await.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{bad}"
        );
    }
    assert_eq!(
        approve(&app, &me, "ZZZZZZ").await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(poll(&app, "ZZZZZZ").await.status, StatusCode::NOT_FOUND);

    // a code with spaces in the middle and around it
    let code = pair_start(&app).await;
    let spaced = format!("  {} {}  ", &code[..3], &code[3..]);
    assert_eq!(
        approve(&app, &me, &spaced).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(poll(&app, &code).await.body["status"], "approved");

    // approval without sign-in and without permission (a role without devices.pair)
    let code = pair_start(&app).await;
    let unauth = app
        .post("/api/v1/auth/pair/approve", None, json!({ "code": code }))
        .await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);
    set_user_permissions(&app, &admin_token, json!([])).await;
    assert_eq!(
        approve(&app, &me, &code).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(poll(&app, &code).await.body["status"], "pending");
    set_user_permissions(&app, &admin_token, json!(["devices.pair"])).await;

    // approval at the last moment: the TV still has a window to pick it up
    set_expiry(&app, &code, 1).await;
    assert_eq!(
        approve(&app, &me, &code).await.status,
        StatusCode::NO_CONTENT
    );
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    // another start meanwhile cleans up expired codes – an approved one must not disappear
    pair_start(&app).await;
    let late = poll(&app, &code).await;
    assert_eq!(late.body["status"], "approved", "{}", late.raw);

    // an approved but unclaimed code does not create a device
    let before = device_count(&app, &me).await;
    let code = pair_start(&app).await;
    assert_eq!(
        approve(&app, &me, &code).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        device_count(&app, &me).await,
        before,
        "no device until collected"
    );
    expire(&app, &code).await;
    assert_eq!(poll(&app, &code).await.status, StatusCode::GONE);
    assert_eq!(
        approve(&app, &me, &code).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(device_count(&app, &me).await, before);

    // an expired unapproved code
    let code = pair_start(&app).await;
    expire(&app, &code).await;
    assert_eq!(approve(&app, &me, &code).await.status, StatusCode::GONE);
    assert_eq!(poll(&app, &code).await.status, StatusCode::GONE);

    // a device deleted between claiming and a repeated request
    let code = pair_start(&app).await;
    approve(&app, &me, &code).await;
    let first = poll(&app, &code).await;
    let device_id = token(&first.body, "device_id");
    let removed = app
        .call(
            axum::http::Method::DELETE,
            &format!("/api/v1/devices/{device_id}"),
            Some(&me),
            None,
        )
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.raw);
    assert_eq!(poll(&app, &code).await.status, StatusCode::GONE);

    // concurrent requests for the same code: both succeed, there is one device
    let code = pair_start(&app).await;
    approve(&app, &me, &code).await;
    let before = device_count(&app, &me).await;
    let (a, b) = tokio::join!(poll(&app, &code), poll(&app, &code));
    assert_eq!(a.body["status"], "approved", "{}", a.raw);
    assert_eq!(b.body["status"], "approved", "{}", b.raw);
    assert_eq!(a.body["device_id"], b.body["device_id"]);
    assert_eq!(device_count(&app, &me).await, before + 1);

    // a user blocked after approval: the code expires, no tokens
    let code = pair_start(&app).await;
    approve(&app, &me, &code).await;
    let user_id = user["user"]["id"].as_str().unwrap();
    let disable = app
        .call(
            axum::http::Method::PATCH,
            &format!("/api/v1/admin/users/{user_id}"),
            Some(&admin_token),
            Some(json!({ "disabled": true })),
        )
        .await;
    assert_eq!(disable.status, StatusCode::OK);
    assert_eq!(poll(&app, &code).await.status, StatusCode::GONE);
    assert_eq!(poll(&app, &code).await.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn roles_and_last_admin_protection(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = app.setup_admin().await;
    let admin_token = token(&admin, "access_token");
    let user = app.create_user(&admin_token, "petra").await;
    let user_token = token(&user, "access_token");

    assert_eq!(
        app.get("/api/v1/admin/settings", Some(&user_token))
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.get("/api/v1/admin/users", Some(&user_token))
            .await
            .status,
        StatusCode::FORBIDDEN
    );

    let dup = app
        .post(
            "/api/v1/admin/users",
            Some(&admin_token),
            json!({ "username": "petra", "password": "x-heslo-123", "role": "user" }),
        )
        .await;
    assert_eq!(dup.status, StatusCode::CONFLICT);

    let admin_id = admin["user"]["id"].as_str().unwrap();
    let demote = app
        .call(
            axum::http::Method::PATCH,
            &format!("/api/v1/admin/users/{admin_id}"),
            Some(&admin_token),
            Some(json!({ "role": "user" })),
        )
        .await;
    assert_eq!(demote.status, StatusCode::CONFLICT);

    // Blocking a user signs them out.
    let user_id = user["user"]["id"].as_str().unwrap();
    let disable = app
        .call(
            axum::http::Method::PATCH,
            &format!("/api/v1/admin/users/{user_id}"),
            Some(&admin_token),
            Some(json!({ "disabled": true })),
        )
        .await;
    assert_eq!(disable.status, StatusCode::OK);
    assert_eq!(disable.body["disabled"], true);
    let refresh = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&user, "refresh_token") }),
        )
        .await;
    assert_eq!(refresh.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login("petra", "heslo-uzivatele").await.status,
        StatusCode::UNAUTHORIZED
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn password_change_logs_out_other_devices(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let first = app.setup_admin().await;
    let second = app.login("admin", ADMIN_PASSWORD).await.body;
    let res = app
        .put(
            "/api/v1/me/password",
            Some(&token(&first, "access_token")),
            json!({ "current_password": ADMIN_PASSWORD, "new_password": "nove-heslo-456" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let other = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&second, "refresh_token") }),
        )
        .await;
    assert_eq!(other.status, StatusCode::UNAUTHORIZED);
    let same = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&first, "refresh_token") }),
        )
        .await;
    assert_eq!(same.status, StatusCode::OK);
    assert_eq!(
        app.login("admin", "nove-heslo-456").await.status,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn admin_signs_in_as_user(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = app.setup_admin().await;
    let admin_token = token(&admin, "access_token");
    let user = app.create_user(&admin_token, "petra").await;
    let user_id = user["user"]["id"].as_str().unwrap().to_owned();
    let device = json!({ "device": { "name": "Firefox", "platform": "web" } });

    let res = app
        .post(
            &format!("/api/v1/admin/users/{user_id}/impersonate"),
            Some(&admin_token),
            device.clone(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["user"]["username"], "petra");
    let as_user = token(&res.body, "access_token");
    let me = app.get("/api/v1/me", Some(&as_user)).await;
    assert_eq!(me.body["user"]["id"], user_id.as_str());
    let devices = app.get("/api/v1/devices", Some(&as_user)).await;
    assert!(devices.raw.contains("admin → Firefox"), "{}", devices.raw);

    // a user must not impersonate anyone, an administrator neither themselves nor another administrator
    let user_token = token(&user, "access_token");
    let admin_id = admin["user"]["id"].as_str().unwrap();
    let forbidden = app
        .post(
            &format!("/api/v1/admin/users/{admin_id}/impersonate"),
            Some(&user_token),
            device.clone(),
        )
        .await;
    assert_eq!(forbidden.status, StatusCode::FORBIDDEN);
    let me_again = app
        .post(
            &format!("/api/v1/admin/users/{admin_id}/impersonate"),
            Some(&admin_token),
            device.clone(),
        )
        .await;
    assert_eq!(me_again.status, StatusCode::CONFLICT);

    // return: the temporary device is deleted, the administrator's session stays valid
    let device_id = res.body["device_id"].as_str().unwrap();
    let removed = app
        .call(
            axum::http::Method::DELETE,
            &format!("/api/v1/devices/{device_id}"),
            Some(&as_user),
            None,
        )
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT, "{}", removed.raw);
    let refresh = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&res.body, "refresh_token") }),
        )
        .await;
    assert_eq!(refresh.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.get("/api/v1/me", Some(&admin_token)).await.status,
        StatusCode::OK
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn devices_sign_out_in_bulk(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let user = app.create_user(&admin, "divak").await;
    app.login("divak", "heslo-uzivatele").await;
    app.login("admin", ADMIN_PASSWORD).await;

    let list = app.get("/api/v1/admin/devices", Some(&admin)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.raw);
    let devices = list.body.as_array().unwrap();
    assert_eq!(devices.len(), 4);
    let mine = devices.iter().find(|d| d["current"] == true).unwrap();
    assert_eq!(mine["origin"], "setup");
    assert_eq!(mine["signed_in"], true);
    assert!(mine["created_at"].is_string());
    let account = user["user"]["id"].clone();
    assert!(
        devices
            .iter()
            .any(|d| d["account_id"] == account && d["origin"] == "login")
    );

    // devices of one account
    let res = app
        .post(
            "/api/v1/admin/devices/sign-out",
            Some(&admin),
            json!({ "account_id": account }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["count"], 2);
    let refresh = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&user, "refresh_token") }),
        )
        .await;
    assert_eq!(refresh.status, StatusCode::UNAUTHORIZED);

    // all except their own
    let res = app
        .post(
            "/api/v1/admin/devices/sign-out",
            Some(&admin),
            json!({ "account_id": null }),
        )
        .await;
    assert_eq!(res.body["count"], 1, "{}", res.raw);
    assert_eq!(device_count(&app, &admin).await, 1);

    // their own other devices
    app.login("admin", ADMIN_PASSWORD).await;
    let res = app
        .post("/api/v1/devices/sign-out-others", Some(&admin), json!({}))
        .await;
    assert_eq!(res.body["count"], 1, "{}", res.raw);
    assert_eq!(device_count(&app, &admin).await, 1);
}
