//! Role content restrictions: only selected storage folders and age rating. Hidden titles are not
//! in the library, search, detail, lists or playback; an administrator sees everything.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// A movie with the file `rel_path` in the root `root`. Returns the item ID.
async fn film(app: &TestApp, admin: &str, root: &str, rel_path: &str, title: &str) -> String {
    let item = app
        .post(
            "/api/v1/admin/items",
            Some(admin),
            json!({ "kind": "movie", "title": title }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let previews = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/analyze"),
            Some(admin),
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": rel_path }] }),
        )
        .await;
    let res = app
        .post(
            &format!("/api/v1/admin/items/{item}/sources/commit"),
            Some(admin),
            json!({ "sources": [{ "preview_id": previews.body[0]["preview_id"] }] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    item
}

fn titles(page: &Value) -> Vec<String> {
    let mut t: Vec<String> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap().to_owned())
        .collect();
    t.sort();
    t
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn folders_and_age_restrict_what_a_role_sees(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin = token(&app.setup_admin().await, "access_token");
    let dir = app.dir.path().join("media").join("Knihovna");
    for folder in ["Kids", "Adults"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    generate_mkv(&dir.join("Kids").join("Pohadka.mkv"));
    generate_mkv(&dir.join("Kids").join("Bez.Hodnoceni.mkv"));
    generate_mkv(&dir.join("Adults").join("Horor.mkv"));
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Knihovna", "path": dir.to_string_lossy() }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tale = film(&app, &admin, &root, "Kids/Pohadka.mkv", "Pohádka").await;
    let unrated = film(
        &app,
        &admin,
        &root,
        "Kids/Bez.Hodnoceni.mkv",
        "Bez hodnocení",
    )
    .await;
    let horror = film(&app, &admin, &root, "Adults/Horor.mkv", "Horor").await;
    let res = app
        .call(
            Method::PATCH,
            &format!("/api/v1/admin/items/{tale}"),
            Some(&admin),
            Some(json!({ "age_rating": 6 })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["age_rating"], 6);

    // role Child: only the Kids folder
    let res = app
        .post(
            "/api/v1/admin/roles",
            Some(&admin),
            json!({ "name": "Dítě", "permissions": [],
                    "library_access": [{ "root_id": root, "path": "/Kids/" }] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(
        res.body["library_access"],
        json!([{ "root_id": root, "path": "Kids" }])
    );
    let child_tokens = app.create_user(&admin, "dite").await;
    let child = token(&child_tokens, "access_token");
    let child_id = child_tokens["user"]["id"].as_str().unwrap().to_owned();
    app.call(
        Method::PATCH,
        &format!("/api/v1/admin/users/{child_id}"),
        Some(&admin),
        Some(json!({ "role": "dite" })),
    )
    .await;

    let page = app.get("/api/v1/items", Some(&child)).await.body;
    assert_eq!(titles(&page), vec!["Bez hodnocení", "Pohádka"], "{page}");
    let page = app.get("/api/v1/items?q=Horor", Some(&child)).await.body;
    assert!(titles(&page).is_empty(), "search hides it too: {page}");
    let res = app
        .get(&format!("/api/v1/items/{horror}"), Some(&child))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    let res = app
        .post(
            "/api/v1/playback/plan",
            Some(&child),
            json!({ "media_item_id": horror }),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.raw);
    let res = app
        .post(
            "/api/v1/playback/plan",
            Some(&child),
            json!({ "media_item_id": tale }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // a list shared by the admin: the child will not see the hidden title in it
    let list = app
        .post(
            "/api/v1/me/lists",
            Some(&admin),
            json!({ "name": "Večer", "visibility": "shared" }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for item in [&tale, &horror] {
        app.call(
            Method::PUT,
            &format!("/api/v1/lists/{list}/items/{item}"),
            Some(&admin),
            None,
        )
        .await;
    }
    let detail = app
        .get(&format!("/api/v1/lists/{list}"), Some(&child))
        .await
        .body;
    let in_list: Vec<&str> = detail["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["title"].as_str().unwrap())
        .collect();
    assert_eq!(in_list, vec!["Pohádka"], "{detail}");

    // age: up to 5 years → Pohádka (6+) disappears, unrated stays
    let content = |max_age: Value, allow_unrated: bool| {
        json!({ "content": { "library_access": [{ "root_id": root, "path": "Kids" }],
                             "max_age": max_age, "allow_unrated": allow_unrated } })
    };
    let res = app
        .call(
            Method::PATCH,
            "/api/v1/admin/roles/dite",
            Some(&admin),
            Some(content(json!(5), true)),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["max_age"], 5);
    let page = app.get("/api/v1/items", Some(&child)).await.body;
    assert_eq!(titles(&page), vec!["Bez hodnocení"], "{page}");
    // up to 12 years, not unrated → only Pohádka
    app.call(
        Method::PATCH,
        "/api/v1/admin/roles/dite",
        Some(&admin),
        Some(content(json!(12), false)),
    )
    .await;
    let page = app.get("/api/v1/items", Some(&child)).await.body;
    assert_eq!(titles(&page), vec!["Pohádka"], "{page}");
    let res = app
        .get(&format!("/api/v1/items/{unrated}"), Some(&child))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);

    // administrator sees everything
    let page = app.get("/api/v1/items", Some(&admin)).await.body;
    assert_eq!(titles(&page).len(), 3, "{page}");

    // invalid locations
    for access in [
        json!([{ "root_id": root, "path": "Kids/../Adults" }]),
        json!([{ "root_id": "01890000-0000-7000-8000-000000000000", "path": "" }]),
    ] {
        let res = app
            .post(
                "/api/v1/admin/roles",
                Some(&admin),
                json!({ "name": "Špatná", "library_access": access }),
            )
            .await;
        assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    }
}
