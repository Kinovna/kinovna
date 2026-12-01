//! User notifications: sending (to whom, by permission, without disabled ones and `except`),
//! listing, marking as read and deleting only one's own.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use kinovna_api::services::notifications;
use kinovna_extensions::notify::Notify;
use serde_json::{Value, json};
use sqlx::MySqlPool;
use uuid::Uuid;

fn id_of(user: &Value) -> Uuid {
    user["user"]["id"].as_str().unwrap().parse().unwrap()
}

fn titles(list: &Value) -> Vec<&str> {
    list["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["title"].as_str().unwrap())
        .collect()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn notifications_flow(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin_tokens = app.setup_admin().await;
    let admin = token(&admin_tokens, "access_token");
    let admin_id = id_of(&app.get("/api/v1/me", Some(&admin)).await.body);
    let divak = token(&app.create_user(&admin, "divak").await, "access_token");
    let divak_id = id_of(&app.get("/api/v1/me", Some(&divak)).await.body);

    // to a selected user, with a link inside Kinovna
    let sent = notifications::send(
        &app.state,
        "plugin:requests",
        Notify {
            users: vec![divak_id],
            title: "  Duna je v knihovně  ".into(),
            body: Some("Požadavek je vyřízený.".into()),
            link: Some("/plugins/requests/requests?id=1".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(sent, 1);
    let list = app.get("/api/v1/me/notifications", Some(&divak)).await;
    assert_eq!(list.status, StatusCode::OK, "{}", list.raw);
    assert_eq!(list.body["unread"], 1);
    assert_eq!(titles(&list.body), ["Duna je v knihovně"]);
    let first = &list.body["items"][0];
    assert_eq!(first["source"], "plugin:requests");
    assert_eq!(first["link"], "/plugins/requests/requests?id=1");
    assert_eq!(first["read"], false);
    let first_id = first["id"].as_str().unwrap().to_owned();
    // an administrator does not see another's notifications
    let theirs = app.get("/api/v1/me/notifications", Some(&admin)).await.body;
    assert_eq!(theirs["unread"], 0);
    assert!(titles(&theirs).is_empty());

    // by permission: only those who have it (an administrator), without the action author
    let sent = notifications::send(
        &app.state,
        "core",
        Notify {
            permission: Some("library.add".into()),
            title: "Nový požadavek".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(sent, 1, "the viewer does not have the permission");
    let sent = notifications::send(
        &app.state,
        "core",
        Notify {
            users: vec![divak_id],
            permission: Some("library.add".into()),
            except: vec![admin_id],
            title: "Komentář".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(sent, 1, "the action author is omitted");

    // an external link and an empty title are rejected
    for (title, link) in [
        ("Ven", "https://evil.example"),
        ("Ven", "//evil.example"),
        ("  ", "/"),
    ] {
        let err = notifications::send(
            &app.state,
            "core",
            Notify {
                users: vec![divak_id],
                title: title.into(),
                link: Some(link.into()),
                ..Default::default()
            },
        )
        .await;
        assert!(err.is_err(), "{title} {link}");
    }

    // newest first, marking one and all as read
    let list = app.get("/api/v1/me/notifications", Some(&divak)).await.body;
    assert_eq!(titles(&list), ["Komentář", "Duna je v knihovně"]);
    assert_eq!(list["unread"], 2);
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/me/notifications/{first_id}/read"),
            Some(&divak),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    // marking as read again is fine, another's notification does not exist
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/me/notifications/{first_id}/read"),
            Some(&divak),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let res = app
        .call(
            Method::POST,
            &format!("/api/v1/me/notifications/{first_id}/read"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.raw);
    let list = app.get("/api/v1/me/notifications", Some(&divak)).await.body;
    assert_eq!(list["unread"], 1);
    assert_eq!(list["items"][1]["read"], true);
    let res = app
        .call(
            Method::POST,
            "/api/v1/me/notifications/read",
            Some(&divak),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    assert_eq!(
        app.get("/api/v1/me/notifications", Some(&divak)).await.body["unread"],
        0
    );

    // deleting: not another's, one's own one and then all
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/me/notifications/{first_id}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.raw);
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/me/notifications/{first_id}"),
            Some(&divak),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    assert_eq!(
        titles(&app.get("/api/v1/me/notifications", Some(&divak)).await.body),
        ["Komentář"]
    );
    let res = app
        .call(
            Method::DELETE,
            "/api/v1/me/notifications",
            Some(&divak),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    assert!(titles(&app.get("/api/v1/me/notifications", Some(&divak)).await.body).is_empty());
    // an administrator's notification stayed
    assert_eq!(
        app.get("/api/v1/me/notifications", Some(&admin)).await.body["unread"],
        1
    );

    // a disabled user gets nothing
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/users/{divak_id}"),
            Some(&admin),
            Some(json!({ "disabled": true })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let sent = notifications::send(
        &app.state,
        "core",
        Notify {
            users: vec![divak_id],
            title: "Nikdo".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(sent, 0);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn old_notifications_are_pruned(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let admin_id = id_of(&app.get("/api/v1/me", Some(&admin)).await.body);
    for n in 0..(notifications::KEEP + 3) {
        notifications::send(
            &app.state,
            "core",
            Notify {
                users: vec![admin_id],
                title: format!("n{n}"),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    let list = app
        .get("/api/v1/me/notifications?limit=200", Some(&admin))
        .await
        .body;
    assert_eq!(list["unread"], notifications::KEEP);
    assert_eq!(
        list["items"][0]["title"],
        format!("n{}", notifications::KEEP + 2)
    );
}
