//! Integration tests of the settings registry, secret values, hot reload and key rotation (S2).

mod common;

use axum::http::StatusCode;
use common::{ADMIN_PASSWORD, GOOD_TOKEN, TestApp, token};
use kinovna_domain::settings::keys;
use serde_json::{Value, json};
use sqlx::MySqlPool;

fn group<'a>(settings: &'a Value, id: &str) -> &'a Value {
    settings["groups"]
        .as_array()
        .unwrap()
        .iter()
        .find(|g| g["id"] == id)
        .unwrap()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn registry_describes_groups_with_schema(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let res = app.get("/api/v1/admin/settings", Some(&admin)).await;
    assert_eq!(res.status, StatusCode::OK);

    let general = group(&res.body, "general");
    assert_eq!(general["values"][keys::SERVER_NAME], "Testovací kino");
    // public_url is normalized (without a trailing slash).
    assert_eq!(
        general["values"][keys::PUBLIC_URL],
        "https://kino.example.cz"
    );
    assert_eq!(
        general["schema"]["properties"][keys::SERVER_NAME]["type"],
        "string"
    );
    assert_eq!(general["testable"], true);

    let playback = group(&res.body, "playback");
    assert_eq!(playback["values"][keys::HLS_SEGMENT_SECONDS], 6);
    assert_eq!(
        playback["schema"]["properties"][keys::HLS_SEGMENT_SECONDS]["maximum"],
        12
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn secrets_are_never_returned(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");

    let res = app.get("/api/v1/admin/settings", Some(&admin)).await;
    assert!(!res.raw.contains(GOOD_TOKEN));
    let metadata = group(&res.body, "metadata");
    assert_eq!(metadata["secrets"][keys::TMDB_TOKEN], true);
    assert!(metadata["values"].get(keys::TMDB_TOKEN).is_none());
    assert_eq!(
        metadata["schema"]["properties"][keys::TMDB_TOKEN]["writeOnly"],
        true
    );

    let new_token = "novy-tajny-token";
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { keys::TMDB_TOKEN: new_token } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert!(!res.raw.contains(new_token));

    let audit = app.get("/api/v1/admin/settings/audit", Some(&admin)).await;
    assert!(!audit.raw.contains(new_token) && !audit.raw.contains(GOOD_TOKEN));
    let entry = audit.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["key"] == keys::TMDB_TOKEN)
        .unwrap();
    assert_eq!(entry["secret"], true);
    assert_eq!(entry["new_value"], Value::Null);
    assert_eq!(entry["changed_by_name"], "admin");

    // The value is encrypted in the DB.
    let stored: String = sqlx::query_scalar("SELECT value FROM settings WHERE `key` = ?")
        .bind(keys::TMDB_TOKEN)
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert!(
        stored.contains("enc:v1:") && !stored.contains(new_token),
        "{stored}"
    );

    // An empty string deletes the secret value.
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { keys::TMDB_TOKEN: "" } }),
        )
        .await;
    assert_eq!(
        group(&res.body, "metadata")["secrets"][keys::TMDB_TOKEN],
        false
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn changes_apply_without_restart(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    assert_eq!(
        app.login("admin", ADMIN_PASSWORD).await.body["expires_in"],
        15 * 60
    );

    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { keys::ACCESS_TOKEN_MINUTES: 5 } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(
        app.login("admin", ADMIN_PASSWORD).await.body["expires_in"],
        5 * 60
    );

    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "reset": [keys::ACCESS_TOKEN_MINUTES] }),
        )
        .await;
    assert_eq!(group(&res.body, "security")["customized"], json!([]));
    assert_eq!(
        app.login("admin", ADMIN_PASSWORD).await.body["expires_in"],
        15 * 60
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn invalid_values_are_rejected_atomically(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": { keys::SERVER_NAME: "Nové jméno", keys::HLS_SEGMENT_SECONDS: 99, "neexistuje.klic": 1 } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let fields: Vec<_> = res.body["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["field"].clone())
        .collect();
    assert!(
        fields.contains(&json!(keys::HLS_SEGMENT_SECONDS))
            && fields.contains(&json!("neexistuje.klic"))
    );
    let settings = app.get("/api/v1/admin/settings", Some(&admin)).await;
    assert_eq!(
        group(&settings.body, "general")["values"][keys::SERVER_NAME],
        "Testovací kino"
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn test_endpoint_uses_unsaved_values(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let saved = app
        .post(
            "/api/v1/admin/settings/test/metadata",
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(saved.body["ok"], true, "{}", saved.raw);
    let unsaved = app
        .post(
            "/api/v1/admin/settings/test/metadata",
            Some(&admin),
            json!({ "values": { keys::TMDB_TOKEN: "jiny" } }),
        )
        .await;
    assert_eq!(unsaved.body["ok"], false);
    assert_eq!(
        app.post("/api/v1/admin/settings/test/jobs", Some(&admin), json!({}))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn aes_rotation_reencrypts_secrets(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let before: String = sqlx::query_scalar("SELECT value FROM settings WHERE `key` = ?")
        .bind(keys::TMDB_TOKEN)
        .fetch_one(app.state.db())
        .await
        .unwrap();

    let res = app
        .post("/api/v1/admin/settings/rotate/aes", Some(&admin), json!({}))
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);

    let after: String = sqlx::query_scalar("SELECT value FROM settings WHERE `key` = ?")
        .bind(keys::TMDB_TOKEN)
        .fetch_one(app.state.db())
        .await
        .unwrap();
    assert_ne!(before, after);
    // After loading from the DB with the new key the value is the same.
    let keyring = app.state.secrets().current().keyring().clone();
    app.state
        .settings()
        .reload(app.state.db(), &keyring)
        .await
        .unwrap();
    assert_eq!(
        app.state.settings().snapshot().str(keys::TMDB_TOKEN),
        GOOD_TOKEN
    );
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn jwt_rotation_logs_everyone_out(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let tokens = app.setup_admin().await;
    let admin = token(&tokens, "access_token");
    let res = app
        .post("/api/v1/admin/settings/rotate/jwt", Some(&admin), json!({}))
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    assert_eq!(
        app.get("/api/v1/me", Some(&admin)).await.status,
        StatusCode::UNAUTHORIZED
    );
    let refresh = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": token(&tokens, "refresh_token") }),
        )
        .await;
    assert_eq!(refresh.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        app.login("admin", ADMIN_PASSWORD).await.status,
        StatusCode::OK
    );
}
