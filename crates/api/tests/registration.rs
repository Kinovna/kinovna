//! Integration tests of registration: invitation links and open registration with approval.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use kinovna_domain::settings::keys;
use serde_json::{Value, json};
use sqlx::MySqlPool;

const PASSWORD: &str = "registrace-heslo-1";

fn register_body(username: &str, invite: Option<&str>) -> Value {
    json!({
        "username": username,
        "password": PASSWORD,
        "invite": invite,
        "device": { "name": "Test", "platform": "web" },
    })
}

async fn set(app: &TestApp, admin: &str, values: Value) {
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(admin),
            json!({ "values": values }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn closed_registration_refuses_without_invite(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    app.setup_admin().await;
    let info = app.get("/api/v1/auth/registration", None).await;
    assert_eq!(info.body["open"], false);
    assert_eq!(info.body["invite_valid"], Value::Null);

    let res = app
        .post("/api/v1/auth/register", None, register_body("novak", None))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn invite_creates_active_account_until_used_up(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let invite = app
        .post(
            "/api/v1/admin/invites",
            Some(&admin),
            json!({ "role": "user", "max_uses": 1, "valid_days": 7, "access_days": 30, "note": "Pro Petra" }),
        )
        .await;
    assert_eq!(invite.status, StatusCode::CREATED, "{}", invite.raw);
    let code = invite.body["code"].as_str().unwrap().to_owned();
    assert_eq!(invite.body["usable"], true);

    let info = app
        .get(&format!("/api/v1/auth/registration?invite={code}"), None)
        .await;
    assert_eq!(info.body["invite_valid"], true);

    let res = app
        .post(
            "/api/v1/auth/register",
            None,
            register_body("petr", Some(&code)),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["status"], "active");
    assert_eq!(res.body["user"]["role"], "user");
    assert!(res.body["access_token"].is_string());
    assert!(res.body["user"]["access_until"].is_string());

    // used up
    let again = app
        .post(
            "/api/v1/auth/register",
            None,
            register_body("pavel", Some(&code)),
        )
        .await;
    assert_eq!(again.status, StatusCode::GONE, "{}", again.raw);
    let info = app
        .get(&format!("/api/v1/auth/registration?invite={code}"), None)
        .await;
    assert_eq!(info.body["invite_valid"], false);
    let list = app.get("/api/v1/admin/invites", Some(&admin)).await;
    assert_eq!(list.body[0]["uses"], 1);
    assert_eq!(list.body[0]["usable"], false);

    // a cancelled invitation is gone
    let id = list.body[0]["id"].as_str().unwrap().to_owned();
    let del = app
        .call(
            Method::DELETE,
            &format!("/api/v1/admin/invites/{id}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(del.status, StatusCode::NO_CONTENT);
    assert_eq!(app.login("petr", PASSWORD).await.status, StatusCode::OK);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn open_registration_waits_for_approval(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    set(
        &app,
        &admin,
        json!({ keys::REGISTRATION_OPEN: true, keys::REGISTRATION_ROLE: "admin" }),
    )
    .await;

    let res = app
        .post("/api/v1/auth/register", None, register_body("jana", None))
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["status"], "pending");
    assert_eq!(res.body["username"], "jana");
    assert!(res.body.get("access_token").is_none());

    let login = app.login("jana", PASSWORD).await;
    assert_eq!(login.status, StatusCode::UNAUTHORIZED);
    assert_eq!(login.body["code"], "approval_pending");
    // wrong password does not reveal the waiting account
    let wrong = app.login("jana", "spatne-heslo-123").await;
    assert_eq!(wrong.body["code"], "invalid_credentials");

    let users = app.get("/api/v1/admin/users", Some(&admin)).await;
    let jana = users
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "jana")
        .unwrap()
        .clone();
    assert_eq!(jana["approval_pending"], true);
    assert_eq!(jana["disabled"], true);
    // the administrator role is never given by open registration
    assert_eq!(jana["role"], "user");

    let id = jana["id"].as_str().unwrap();
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{id}"),
            Some(&admin),
            Some(json!({ "disabled": false })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["approval_pending"], false);
    assert_eq!(app.login("jana", PASSWORD).await.status, StatusCode::OK);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn open_registration_without_approval_signs_in(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    set(
        &app,
        &admin,
        json!({ keys::REGISTRATION_OPEN: true, keys::REGISTRATION_APPROVAL: false }),
    )
    .await;
    let res = app
        .post("/api/v1/auth/register", None, register_body("eva", None))
        .await;
    assert_eq!(res.body["status"], "active", "{}", res.raw);
    assert!(res.body["user"]["access_until"].is_null());

    let taken = app
        .post("/api/v1/auth/register", None, register_body("eva", None))
        .await;
    assert_eq!(taken.status, StatusCode::CONFLICT);
}
