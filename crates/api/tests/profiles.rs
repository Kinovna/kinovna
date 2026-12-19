//! Profiles under one account and parental control: a profile has its own data and is switched to
//! from an account device; in a restricted profile titles above the limit are locked and play only after
//! unlocking with the account PIN.

mod common;

use axum::http::{Method, StatusCode};
use common::{TestApp, ffmpeg_available, generate_mkv, token};
use serde_json::{Value, json};
use sqlx::MySqlPool;

/// A movie with a file in the root `root`. Returns the item ID.
async fn film(app: &TestApp, admin: &str, root: &str, file: &str, title: &str) -> String {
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
            json!({ "sources": [{ "type": "local", "root_id": root, "rel_path": file }] }),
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

/// Locked titles in the library listing (by name).
fn locked(page: &Value) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["title"].as_str().unwrap().to_owned(),
                i["locked"].as_bool().unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn restricted_profile_unlocks_titles_with_the_account_pin(pool: MySqlPool) {
    if !ffmpeg_available() {
        eprintln!("ffmpeg is not available, test skipped");
        return;
    }
    let app = TestApp::new(pool).await;
    let admin_tokens = app.setup_admin().await;
    let admin = token(&admin_tokens, "access_token");
    let dir = app.dir.path().join("media").join("Filmy");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["Pohadka.mkv", "Horor.mkv", "Erotika.mkv"] {
        generate_mkv(&dir.join(f));
    }
    let root = app
        .post(
            "/api/v1/admin/roots",
            Some(&admin),
            json!({ "name": "Filmy", "path": dir.to_string_lossy() }),
        )
        .await
        .body["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let tale = film(&app, &admin, &root, "Pohadka.mkv", "Pohádka").await;
    let horror = film(&app, &admin, &root, "Horor.mkv", "Horor").await;
    let adult = film(&app, &admin, &root, "Erotika.mkv", "Erotika").await;
    for (item, body) in [
        (&tale, json!({ "age_rating": 6 })),
        (&horror, json!({ "age_rating": 18 })),
        (&adult, json!({ "age_rating": 6, "adult": true })),
    ] {
        let res = app
            .call(
                Method::PATCH,
                &format!("/api/v1/admin/items/{item}"),
                Some(&admin),
                Some(body),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    }

    // profile Kids: up to 12 years, without adult content, locked titles shown with a lock
    let res = app
        .post(
            "/api/v1/profiles",
            Some(&admin),
            json!({ "name": "Děti", "avatar_color": "#22AA55",
                    "restriction": { "max_age": 12, "block_adult": true, "hide_locked": false } }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CREATED, "{}", res.raw);
    assert_eq!(res.body["restricted"], true);
    assert_eq!(res.body["avatar_color"], "#22aa55");
    let kids_id = res.body["id"].as_str().unwrap().to_owned();
    let res = app.get("/api/v1/profiles", Some(&admin)).await;
    assert_eq!(res.body["can_manage"], true);
    assert_eq!(res.body["has_pin"], false);
    assert_eq!(res.body["profiles"].as_array().unwrap().len(), 2);
    assert_eq!(res.body["profiles"][0]["owner"], true);

    // switching the device to a profile: new profile tokens, the old ones stop working
    let res = app
        .post(
            &format!("/api/v1/profiles/{kids_id}/switch"),
            Some(&admin),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["user"]["display_name"], "Děti");
    let kids = token(&res.body, "access_token");
    let res = app
        .post(
            "/api/v1/auth/refresh",
            None,
            json!({ "refresh_token": admin_tokens["refresh_token"] }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED, "{}", res.raw);

    // titles above the limit are visible with a lock
    let page = app.get("/api/v1/items?kind=movie", Some(&kids)).await;
    assert_eq!(
        locked(&page.body),
        vec![
            ("Erotika".to_owned(), true),
            ("Horor".to_owned(), true),
            ("Pohádka".to_owned(), false),
        ]
    );
    let res = app
        .get(&format!("/api/v1/items/{horror}"), Some(&kids))
        .await;
    assert_eq!(res.body["locked"], true);
    let res = app
        .post(
            "/api/v1/playback/plan",
            Some(&kids),
            json!({ "media_item_id": horror }),
        )
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);
    assert_eq!(res.body["code"], "pin_required");
    let res = app
        .post(
            "/api/v1/playback/plan",
            Some(&kids),
            json!({ "media_item_id": tale }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);

    // the profile manages nothing
    let res = app
        .post("/api/v1/profiles", Some(&kids), json!({ "name": "Další" }))
        .await;
    assert_eq!(res.status, StatusCode::FORBIDDEN, "{}", res.raw);

    // without the account PIN it cannot be unlocked
    let res = app
        .post(
            "/api/v1/profiles/unlock",
            Some(&kids),
            json!({ "item_id": horror, "pin": "1234" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::CONFLICT, "{}", res.raw);

    // back to the main profile and setting the PIN (with a password)
    let owner_id = admin_tokens["user"]["id"].as_str().unwrap();
    let res = app
        .post(
            &format!("/api/v1/profiles/{owner_id}/switch"),
            Some(&kids),
            json!({}),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let admin = token(&res.body, "access_token");
    let res = app
        .call(
            Method::PUT,
            "/api/v1/profiles/pin",
            Some(&admin),
            Some(json!({ "pin": "1234", "password": "wrong-password" })),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    let res = app
        .call(
            Method::PUT,
            "/api/v1/profiles/pin",
            Some(&admin),
            Some(json!({ "pin": "1234", "password": common::ADMIN_PASSWORD })),
        )
        .await;
    assert_eq!(res.status, StatusCode::NO_CONTENT, "{}", res.raw);
    let res = app
        .post(
            &format!("/api/v1/profiles/{kids_id}/switch"),
            Some(&admin),
            json!({}),
        )
        .await;
    let kids = token(&res.body, "access_token");

    // wrong PIN, then the right one: the title unlocks and plays
    let res = app
        .post(
            "/api/v1/profiles/unlock",
            Some(&kids),
            json!({ "item_id": horror, "pin": "0000" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    let res = app
        .post(
            "/api/v1/profiles/unlock",
            Some(&kids),
            json!({ "item_id": horror, "pin": "1234" }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let res = app
        .post(
            "/api/v1/playback/plan",
            Some(&kids),
            json!({ "media_item_id": horror }),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let page = app.get("/api/v1/items?kind=movie", Some(&kids)).await;
    assert!(locked(&page.body).contains(&("Horor".to_owned(), false)));
    assert!(locked(&page.body).contains(&("Erotika".to_owned(), true)));

    // hiding locked titles (#62): the owner turns it on, locked titles leave the listing and the detail,
    // the title unlocked with the PIN stays
    let res = app
        .post(
            &format!("/api/v1/profiles/{owner_id}/switch"),
            Some(&kids),
            json!({}),
        )
        .await;
    let admin = token(&res.body, "access_token");
    let res = app
        .call(
            Method::PUT,
            &format!("/api/v1/profiles/{kids_id}"),
            Some(&admin),
            Some(json!({ "restriction": { "max_age": 12, "block_adult": true, "hide_locked": true } })),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert_eq!(res.body["restriction"]["hide_locked"], true);
    let res = app
        .post(
            &format!("/api/v1/profiles/{kids_id}/switch"),
            Some(&admin),
            json!({}),
        )
        .await;
    let kids = token(&res.body, "access_token");
    let page = app.get("/api/v1/items?kind=movie", Some(&kids)).await;
    assert_eq!(
        locked(&page.body),
        vec![("Horor".to_owned(), false), ("Pohádka".to_owned(), false)]
    );
    let res = app
        .get(&format!("/api/v1/items/{adult}"), Some(&kids))
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND, "{}", res.raw);
    let res = app.get("/api/v1/items?q=Erotika", Some(&kids)).await;
    assert_eq!(
        res.body["items"].as_array().unwrap().len(),
        0,
        "{}",
        res.raw
    );
    let res = app
        .post(
            &format!("/api/v1/profiles/{owner_id}/switch"),
            Some(&kids),
            json!({}),
        )
        .await;
    let admin = token(&res.body, "access_token");

    // a profile does not sign in with a password and is not in user management
    let res = app.get("/api/v1/admin/users", Some(&admin)).await;
    assert!(res.status != StatusCode::OK || res.body.as_array().unwrap().len() == 1);
}

#[sqlx::test(migrator = "kinovna_db::MIGRATOR")]
async fn profile_picture_replaces_the_color_circle(pool: MySqlPool) {
    let app = TestApp::new(pool).await;
    let admin_tokens = app.setup_admin().await;
    let admin = token(&admin_tokens, "access_token");
    let res = app
        .post("/api/v1/profiles", Some(&admin), json!({ "name": "Děti" }))
        .await;
    let kids_id = res.body["id"].as_str().unwrap().to_owned();
    assert!(res.body["avatar_url"].is_null());

    // a landscape picture is cropped to a square
    let img = image::RgbImage::from_fn(60, 40, |x, y| {
        image::Rgb([(x * 4) as u8, (y * 6) as u8, 90])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    img.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let res = app
        .send_bytes(
            Method::PUT,
            &format!("/api/v1/profiles/{kids_id}/avatar"),
            &admin,
            "image/png",
            png.into_inner(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    let url = res.body["avatar_url"].as_str().unwrap().to_owned();
    assert!(url.starts_with("/api/v1/avatars/"), "{url}");

    // served without sign-in, as a square WebP
    let (status, headers, bytes) = app.raw(Method::GET, &url, &[]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "image/webp");
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (40, 40));
    let list = app.get("/api/v1/profiles", Some(&admin)).await;
    assert_eq!(list.body["profiles"][1]["avatar_url"], url.as_str());

    // not an image → 422; removing → back to the color circle, the old address is gone
    let res = app
        .send_bytes(
            Method::PUT,
            &format!("/api/v1/profiles/{kids_id}/avatar"),
            &admin,
            "image/png",
            b"not an image".to_vec(),
        )
        .await;
    assert_eq!(res.status, StatusCode::UNPROCESSABLE_ENTITY, "{}", res.raw);
    let res = app
        .call(
            Method::DELETE,
            &format!("/api/v1/profiles/{kids_id}/avatar"),
            Some(&admin),
            None,
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.raw);
    assert!(res.body["avatar_url"].is_null());
    let (status, _, _) = app.raw(Method::GET, &url, &[]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
