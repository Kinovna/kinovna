//! Lists: favorites and "want to watch" (created automatically), custom lists, order, sharing
//! and permissions, state in the item detail and rows on the home screen.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

async fn movie(app: &TestApp, admin: &str, title: &str) -> String {
    app.post(
        "/api/v1/admin/items",
        Some(admin),
        json!({ "kind": "movie", "title": title }),
    )
    .await
    .body["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn find<'a>(lists: &'a Value, kind: &str) -> &'a Value {
    lists
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["kind"] == kind)
        .unwrap()
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn favorites_watchlist_and_custom_lists(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let user = token(&app.create_user(&admin, "divak").await, "access_token");
    let a = movie(&app, &admin, "Alien").await;
    let b = movie(&app, &admin, "Blade Runner").await;
    let c = movie(&app, &admin, "Contact").await;

    // favorites and want to watch exist immediately
    let lists = app.get("/api/v1/me/lists", Some(&admin)).await.body;
    assert_eq!(find(&lists, "favorites")["item_count"], 0);
    assert_eq!(find(&lists, "watchlist")["own"], true);

    // heart and bookmark on an item
    for path in [
        format!("/api/v1/items/{a}/favorite"),
        format!("/api/v1/items/{b}/watchlist"),
    ] {
        let res = app.call(Method::PUT, &path, Some(&admin), None).await;
        assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    }
    let detail = app
        .get(&format!("/api/v1/items/{a}"), Some(&admin))
        .await
        .body;
    assert_eq!(detail["user_data"]["favorite"], true);
    assert_eq!(detail["user_data"]["watchlist"], false);
    // only for the given user
    let other = app
        .get(&format!("/api/v1/items/{a}"), Some(&user))
        .await
        .body;
    assert_eq!(
        other["user_data"]["favorite"], false,
        "only the owner sees it"
    );

    let home = app.get("/api/v1/home", Some(&admin)).await.body;
    let ids: Vec<&str> = home["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&"core.favorites") && ids.contains(&"core.watchlist"),
        "{ids:?}"
    );

    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/items/{a}/favorite"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let detail = app
        .get(&format!("/api/v1/items/{a}"), Some(&admin))
        .await
        .body;
    assert_eq!(detail["user_data"]["favorite"], false);

    // custom list: items, order, membership in the detail
    let res = app
        .post(
            "/api/v1/me/lists",
            Some(&admin),
            json!({ "name": "  Sci-fi  ", "description": "nejlepší" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["name"], "Sci-fi");
    let list = res.body["id"].as_str().unwrap().to_owned();
    for item in [&a, &b, &c, &a] {
        let res = app
            .call(
                Method::PUT,
                &format!("/api/v1/lists/{list}/items/{item}"),
                Some(&admin),
                None,
            )
            .await;
        assert_eq!(res.status, StatusCode::NO_CONTENT);
    }
    let detail = app
        .get(&format!("/api/v1/lists/{list}"), Some(&admin))
        .await
        .body;
    let titles = |d: &Value| -> Vec<String> {
        d["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["title"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        titles(&detail),
        ["Alien", "Blade Runner", "Contact"],
        "duplicates ignored"
    );
    assert_eq!(detail["list"]["item_count"], 3);
    let res = app
        .put(
            &format!("/api/v1/lists/{list}/order"),
            Some(&admin),
            json!({ "items": [c, a] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let detail = app
        .get(&format!("/api/v1/lists/{list}"), Some(&admin))
        .await
        .body;
    assert_eq!(titles(&detail), ["Contact", "Alien", "Blade Runner"]);
    let item = app
        .get(&format!("/api/v1/items/{b}"), Some(&admin))
        .await
        .body;
    assert_eq!(item["user_data"]["lists"], json!([list]));

    // others do not see a private list, a shared one they only read
    assert_eq!(
        app.get(&format!("/api/v1/lists/{list}"), Some(&user))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/lists/{list}"),
            Some(&admin),
            Some(json!({ "visibility": "shared", "name": "Sci-fi klasika" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["name"], "Sci-fi klasika");
    let lists = app.get("/api/v1/me/lists", Some(&user)).await.body;
    let shared = lists
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == list.as_str())
        .unwrap();
    assert_eq!(shared["own"], false);
    assert_eq!(shared["owner"], "admin");
    assert_eq!(
        app.get(&format!("/api/v1/lists/{list}"), Some(&user))
            .await
            .status,
        StatusCode::OK
    );
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/lists/{list}/items/{a}"),
            Some(&user),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);

    // validation and deletion
    let res = app
        .post("/api/v1/me/lists", Some(&admin), json!({ "name": " " }))
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY);
    let favorites = find(
        &app.get("/api/v1/me/lists", Some(&admin)).await.body,
        "favorites",
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/lists/{favorites}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/lists/{list}"),
            Some(&user),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/lists/{list}"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT);
    let item = app
        .get(&format!("/api/v1/items/{b}"), Some(&admin))
        .await
        .body;
    assert_eq!(item["user_data"]["lists"], json!([]));
}

async fn add(app: &TestApp, who: &str, list: &str, item: &str) -> StatusCode {
    let path = format!("/api/v1/lists/{list}/items/{item}");
    app.call(Method::PUT, &path, Some(who), None).await.status
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn sharing_custom_lists_with_users(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let editor = token(&app.create_user(&admin, "editor").await, "access_token");
    let viewer = token(&app.create_user(&admin, "viewer").await, "access_token");
    let stranger = token(&app.create_user(&admin, "stranger").await, "access_token");
    let a = movie(&app, &admin, "Alien").await;
    let b = movie(&app, &admin, "Blade Runner").await;

    let users = app.get("/api/v1/users", Some(&admin)).await.body;
    let id_of = |name: &str| {
        users
            .as_array()
            .unwrap()
            .iter()
            .find(|u| u["username"] == name)
            .unwrap()["id"]
            .clone()
    };
    assert_eq!(users.as_array().unwrap().len(), 3, "others only: {users}");

    let list = app
        .post(
            "/api/v1/me/lists",
            Some(&admin),
            json!({ "name": "Sci-fi" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(add(&app, &admin, &list, &a).await, StatusCode::NO_CONTENT);

    // others do not see a private list
    let res = app
        .get(&format!("/api/v1/lists/{list}"), Some(&viewer))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // sharing: an editor may edit items, a viewer only read
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/lists/{list}/shares"),
            Some(&admin),
            Some(json!({ "shares": [
                { "user_id": id_of("editor"), "can_edit": true },
                { "user_id": id_of("viewer") }
            ] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body.as_array().unwrap().len(), 2);
    let mine = app
        .get(&format!("/api/v1/lists/{list}"), Some(&admin))
        .await
        .body;
    assert_eq!(mine["list"]["share_count"], 2);

    let seen = app
        .get(&format!("/api/v1/lists/{list}"), Some(&viewer))
        .await
        .body;
    assert_eq!(seen["list"]["own"], false);
    assert_eq!(seen["list"]["can_edit"], false);
    assert_eq!(seen["list"]["owner"], "admin");
    assert_eq!(add(&app, &viewer, &list, &b).await, StatusCode::FORBIDDEN);

    let lists = app.get("/api/v1/me/lists", Some(&editor)).await.body;
    let shared = lists
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["id"] == list.as_str())
        .unwrap();
    assert_eq!(shared["can_edit"], true);
    assert_eq!(add(&app, &editor, &list, &b).await, StatusCode::NO_CONTENT);
    // the item detail shows membership even in another's list that they may edit
    let detail = app
        .get(&format!("/api/v1/items/{b}"), Some(&editor))
        .await
        .body;
    assert_eq!(detail["user_data"]["lists"], json!([list]));
    // an editor may reorder, only the owner may rename, share and delete
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/lists/{list}/order"),
            Some(&editor),
            Some(json!({ "items": [b, a] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    for (method, path, body) in [
        (
            Method::PATCH,
            format!("/api/v1/lists/{list}"),
            Some(json!({ "name": "X" })),
        ),
        (Method::GET, format!("/api/v1/lists/{list}/shares"), None),
        (Method::DELETE, format!("/api/v1/lists/{list}"), None),
    ] {
        let res = app.call(method, &path, Some(&editor), body).await;
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{path}");
    }
    let order = app
        .get(&format!("/api/v1/lists/{list}"), Some(&admin))
        .await
        .body;
    assert_eq!(order["items"][0]["id"], b.as_str());

    // others still nothing
    let res = app
        .get(&format!("/api/v1/lists/{list}"), Some(&stranger))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // favorites cannot be shared, nor with oneself
    let favorites = find(
        &app.get("/api/v1/me/lists", Some(&admin)).await.body,
        "favorites",
    )["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/lists/{favorites}/shares"),
            Some(&admin),
            Some(json!({ "shares": [{ "user_id": id_of("editor") }] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT);

    // unsharing
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/lists/{list}/shares"),
            Some(&admin),
            Some(json!({ "shares": [] })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let res = app
        .get(&format!("/api/v1/lists/{list}"), Some(&editor))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // sharing with everyone for editing: anyone adds, sees the list in the overview
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/lists/{list}/shares"),
            Some(&admin),
            Some(json!({ "shares": [], "everyone": "shared_edit" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/lists/{list}/items/{a}"),
            Some(&stranger),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let lists = app.get("/api/v1/me/lists", Some(&stranger)).await.body;
    assert!(
        lists
            .as_array()
            .unwrap()
            .iter()
            .any(|l| l["id"] == list.as_str() && l["can_edit"] == true),
        "{lists}"
    );
    // read-only for everyone
    app.call(
        Method::PUT,
        &format!("/api/v1/lists/{list}/shares"),
        Some(&admin),
        Some(json!({ "shares": [], "everyone": "shared" })),
    )
    .await;
    assert_eq!(add(&app, &stranger, &list, &a).await, StatusCode::FORBIDDEN);
}
