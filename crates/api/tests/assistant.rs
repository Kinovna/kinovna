//! Server administration for plugins (`host.system.*`) end to end on the Assistant plugin: the
//! model (an OpenAI-compatible mock) reads the logs through the host API with the asking user's
//! permissions, secrets are removed, a proposed action runs only after confirmation; and the
//! host API itself refuses users without the permission.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::plugins::plugin_package_with_ui;
use common::{TestApp, token};
use kinovna_api::services::system_host::HostSystem;
use kinovna_extensions::system::{SystemHost, ops};
use serde_json::{Value, json};
use sqlx::MySqlPool;
use uuid::Uuid;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

async fn call(app: &TestApp, token: &str, method: &str, params: Value) -> common::Response {
    app.post(
        "/api/v1/plugin-pages/assistant/chat/call",
        Some(token),
        json!({ "method": method, "params": params }),
    )
    .await
}

fn completion(message: Value) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "choices": [{ "index": 0, "finish_reason": if message.get("tool_calls").is_some() { "tool_calls" } else { "stop" }, "message": message }]
    }))
}

fn tool_call(id: &str, name: &str, args: Value) -> Value {
    json!({ "role": "assistant", "content": null, "tool_calls": [
        { "id": id, "type": "function", "function": { "name": name, "arguments": args.to_string() } }
    ]})
}

async fn user_id(app: &TestApp, token: &str) -> Uuid {
    let me = app.get("/api/v1/me", Some(token)).await;
    assert_eq!(me.status, StatusCode::OK, "{}", me.raw);
    me.body["user"]["id"].as_str().unwrap().parse().unwrap()
}

/// Waits for the run to finish and returns the conversation.
async fn finished(app: &TestApp, token: &str, id: &str) -> Value {
    for _ in 0..100 {
        let conv = call(app, token, "conversation", json!({ "id": id })).await;
        assert_eq!(conv.status, StatusCode::OK, "{}", conv.raw);
        if conv.body["running"] == false {
            return conv.body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the assistant did not finish");
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn assistant_reads_logs_with_user_permissions(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    app.state.telemetry().record(
        json!({
            "timestamp": "2026-12-21T10:00:00Z", "level": "WARN", "target": "kinovna_plugins",
            "fields": { "message": "assistant-e2e marker", "plugin": "trakt", "url": "https://x/?token=supersecret123" }
        })
        .to_string(),
    );
    app.state.telemetry().record(
        json!({ "level": "INFO", "target": "kinovna", "fields": { "message": "assistant-e2e info only" } }).to_string(),
    );

    // install with a stub UI; the permissions include system.read and system.manage
    let package = plugin_package_with_ui("assistant", &[("index.html", "<!doctype html>")]);
    let res = app
        .send_bytes(
            Method::POST,
            "/api/v1/admin/plugins/upload",
            &admin,
            "application/zip",
            package,
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["running"], true, "{}", res.raw);

    // not configured yet: the page says so
    let status = call(&app, &admin, "status", json!({})).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.raw);
    assert_eq!(status.body["configured"], false);
    assert_eq!(status.body["operator"], true);

    let llm = MockServer::start().await;
    let res = app
        .put(
            "/api/v1/admin/settings",
            Some(&admin),
            json!({ "values": {
                "plugin.assistant.provider": "openai",
                "plugin.assistant.openai_url": format!("{}/v1", llm.uri()),
                "plugin.assistant.openai_model": "test-model",
            }}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // after the confirmed action the assistant goes on by itself
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("the user confirmed"))
        .respond_with(completion(
            json!({ "role": "assistant", "content": "Checked: the cleanup ran." }),
        ))
        .with_priority(1)
        .mount(&llm)
        .await;
    // 1st answer: read the logs; 2nd (after the tool result): propose a restart; 3rd: final text
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"role\":\"tool\""))
        .and(body_string_contains("\"tool_call_id\":\"c2\""))
        .respond_with(completion(json!({ "role": "assistant", "content": "Trakt warns; run the cleanup with the button." })))
        .with_priority(2)
        .mount(&llm)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .and(body_string_contains("\"role\":\"tool\""))
        .respond_with(completion(tool_call(
            "c2",
            "propose_action",
            json!({ "op": "task_run", "target": "cleanup", "label": "Run cleanup", "reason": "warning" }),
        )))
        .with_priority(3)
        .mount(&llm)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(completion(tool_call(
            "c1",
            "get_logs",
            json!({ "level": "warn", "contains": "assistant-e2e" }),
        )))
        .with_priority(4)
        .mount(&llm)
        .await;

    let sent = call(
        &app,
        &admin,
        "send",
        json!({ "text": "Why does Trakt fail?" }),
    )
    .await;
    assert_eq!(sent.status, StatusCode::OK, "{}", sent.raw);
    let id = sent.body["id"].as_str().unwrap().to_owned();
    let conv = finished(&app, &admin, &id).await;

    let items = conv["items"].as_array().unwrap();
    let logs = items
        .iter()
        .find(|i| i["name"] == "get_logs")
        .expect("get_logs step");
    let output = logs["output"].as_str().unwrap();
    assert_eq!(logs["is_error"], false, "{output}");
    assert!(
        output.contains("WARN kinovna_plugins [trakt] assistant-e2e marker"),
        "{output}"
    );
    // the minimum level filter and the secret removal happen before the model sees anything
    assert!(!output.contains("info only"), "{output}");
    assert!(!output.contains("supersecret123"), "{output}");
    assert_eq!(
        items.last().unwrap()["text"],
        "Trakt warns; run the cleanup with the button."
    );

    // the model got the system prompt, the tools and the cleaned log
    let requests = llm.received_requests().await.unwrap();
    let first: Value = requests[0].body_json().unwrap();
    assert_eq!(first["model"], "test-model");
    let tools: Vec<&str> = first["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert!(
        tools.contains(&"get_logs") && tools.contains(&"propose_action"),
        "{tools:?}"
    );
    assert!(
        !requests
            .iter()
            .any(|r| String::from_utf8_lossy(&r.body).contains("supersecret123"))
    );

    // the proposed action waits for confirmation, then runs with the user's permissions
    let action = &conv["actions"][0];
    assert_eq!(action["status"], "pending", "{conv}");
    let resolved = call(
        &app,
        &admin,
        "resolve",
        json!({ "id": id, "action": action["id"], "confirm": true }),
    )
    .await;
    assert_eq!(resolved.status, StatusCode::OK, "{}", resolved.raw);
    assert_eq!(resolved.body["status"], "running", "{}", resolved.raw);
    let conv = finished(&app, &admin, &id).await;
    assert_eq!(conv["actions"][0]["status"], "done", "{conv}");
    let items = conv["items"].as_array().unwrap();
    assert_eq!(items[items.len() - 2]["kind"], "note");
    assert_eq!(items[items.len() - 1]["text"], "Checked: the cleanup ran.");
    // an action runs once
    let again = call(
        &app,
        &admin,
        "resolve",
        json!({ "id": id, "action": action["id"], "confirm": true }),
    )
    .await;
    assert_eq!(again.status, StatusCode::BAD_REQUEST, "{}", again.raw);

    // conversations are per user
    let list = call(&app, &admin, "conversations", json!({})).await;
    assert_eq!(list.body.as_array().unwrap().len(), 1, "{}", list.raw);

    // a regular user (default role: plugin.*.use) gets the assistant without server tools
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let status = call(&app, &user, "status", json!({})).await;
    assert_eq!(status.status, StatusCode::OK, "{}", status.raw);
    assert_eq!(status.body["operator"], false);
    // and cannot read someone else's conversation
    let other = call(&app, &user, "conversation", json!({ "id": id })).await;
    assert_eq!(other.status, StatusCode::NOT_FOUND, "{}", other.raw);

    // the host API decides by the user's own permissions: admin yes, viewer no
    let host = HostSystem::new(app.state.clone());
    let admin_id = user_id(&app, &admin).await;
    let viewer_id = user_id(&app, &user).await;
    let logs = host
        .call(admin_id, ops::LOGS, json!({ "contains": "assistant-e2e" }))
        .await
        .unwrap();
    assert_eq!(logs.as_array().unwrap().len(), 2);
    let err = host
        .call(viewer_id, ops::LOGS, json!({}))
        .await
        .unwrap_err();
    assert!(
        matches!(err, kinovna_extensions::ExtError::Unauthorized(_)),
        "{err:?}"
    );
    let err = host
        .call(viewer_id, ops::TASK_RUN, json!({ "id": "cleanup" }))
        .await
        .unwrap_err();
    assert!(
        matches!(err, kinovna_extensions::ExtError::Unauthorized(_)),
        "{err:?}"
    );
    let tasks = host.call(admin_id, ops::TASKS, json!({})).await.unwrap();
    assert!(!tasks.as_array().unwrap().is_empty());

    // the REST API in-process as the user: the same handlers and permissions as the apps
    let info = json!({ "path": "/api/v1/admin/system/info" });
    let r = host
        .call(admin_id, ops::API_GET, info.clone())
        .await
        .unwrap();
    assert_eq!(r["status"], 200, "{r}");
    let r = host.call(viewer_id, ops::API_GET, info).await.unwrap();
    assert_eq!(r["status"], 403, "{r}");
    let spec = host
        .call(
            admin_id,
            ops::API_GET,
            json!({ "path": "/api/v1/openapi.json" }),
        )
        .await
        .unwrap();
    assert!(spec["body"]["paths"]["/api/v1/admin/items/{id}/lock"].is_object());
    // api_get only reads
    assert!(
        host.call(
            admin_id,
            ops::API_GET,
            json!({ "method": "POST", "path": "/api/v1/admin/tasks/cleanup/run" })
        )
        .await
        .is_err()
    );
    let change = json!({
        "method": "PUT",
        "path": "/api/v1/admin/settings",
        "body": { "values": { "plugin.assistant.max_steps": 7 }, "reset": [] }
    });
    let r = host.call(admin_id, ops::API, change.clone()).await.unwrap();
    assert_eq!(r["status"], 200, "{r}");
    let r = host.call(viewer_id, ops::API, change).await.unwrap();
    assert_eq!(r["status"], 403, "{r}");
    // the limit counts what really disappears: a series with 12 episodes is 14 things
    let (series, season) = (Uuid::now_v7(), Uuid::now_v7());
    insert_item(&app, series, None, "series").await;
    insert_item(&app, season, Some(series), "season").await;
    for _ in 0..12 {
        insert_item(&app, Uuid::now_v7(), Some(season), "episode").await;
    }
    let movie = Uuid::now_v7();
    insert_item(&app, movie, None, "movie").await;
    let delete =
        |id: Uuid| json!({ "method": "DELETE", "path": format!("/api/v1/admin/items/{id}") });
    let r = host
        .call(admin_id, ops::API_IMPACT, delete(series))
        .await
        .unwrap();
    assert_eq!(r["deletes"], 14, "{r}");
    let invalid = |r: kinovna_extensions::ExtResult<Value>| {
        assert!(
            matches!(r, Err(kinovna_extensions::ExtError::Invalid(_))),
            "{r:?}"
        );
    };
    invalid(host.call(admin_id, ops::API, delete(series)).await);
    let r = host
        .call(
            admin_id,
            ops::API_GET,
            json!({ "path": format!("/api/v1/items/{series}") }),
        )
        .await
        .unwrap();
    assert_eq!(r["status"], 200, "the series stays: {r}");
    let r = host.call(admin_id, ops::API, delete(movie)).await.unwrap();
    assert_eq!(r["status"], 204, "{r}");
    // deleting through plugin pages and encoded paths never get through
    for (path, method) in [
        ("/api/v1/plugin-pages/filemanager/files/call", "delete_many"),
        (
            "/api/v1/plugin-pages/%66ilemanager/files/call",
            "delete_many",
        ),
        ("/api/v1/plugin-pages/diskmerge/merge/call", "dedupe"),
    ] {
        let p =
            json!({ "method": "POST", "path": path, "body": { "method": method, "params": {} } });
        invalid(host.call(admin_id, ops::API, p).await);
    }
}

const INSERT_ITEM: &str =
    "INSERT INTO media_items (id, parent_id, kind, title, created_at, updated_at)
    VALUES (?, ?, ?, 'x', NOW(6), NOW(6))";

async fn insert_item(app: &TestApp, id: Uuid, parent: Option<Uuid>, kind: &str) {
    sqlx::query(INSERT_ITEM)
        .bind(id)
        .bind(parent)
        .bind(kind)
        .execute(app.state.db())
        .await
        .unwrap();
}
