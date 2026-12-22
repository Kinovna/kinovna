//! What an API request made by a plugin on a user's behalf would delete. The limit counts the
//! real consequences (a series with its episodes, a storage root with its versions), not requests.

use axum::extract::Query;
use axum::http::{Method, Uri};
use kinovna_db::impact;
use kinovna_extensions::{ExtError, ExtResult};
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use crate::state::AppState;

/// Most things one request may delete.
pub const DELETE_MAX: u64 = 10;

/// Plugin page methods that delete. Their reach is known only to the plugin (a folder, a whole
/// batch), so they never run on a user's behalf.
const DELETING: &[&str] = &[
    "delete", "remove", "purge", "clear", "clean", "wipe", "empty", "trash", "erase", "dedup",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Impact {
    /// Things that disappear (0 = the request deletes nothing).
    pub deletes: u64,
    /// Files on disk are deleted too, not only their records.
    pub from_disk: bool,
}

fn longest_list(value: &Value) -> usize {
    match value {
        Value::Array(items) => items
            .len()
            .max(items.iter().map(longest_list).max().unwrap_or(0)),
        Value::Object(map) => map.values().map(longest_list).max().unwrap_or(0),
        _ => 0,
    }
}

fn count(value: sqlx::Result<i64>) -> ExtResult<u64> {
    value
        .map(|n| u64::try_from(n).unwrap_or(0))
        .map_err(|e| ExtError::Other(e.to_string()))
}

/// Path of the REST API split into segments. Percent-encoding is refused: the router decodes it
/// only later, so an encoded name would slip past the rules below.
fn segments(uri: &Uri) -> ExtResult<Vec<&str>> {
    let path = uri.path();
    let rest = path
        .strip_prefix("/api/v1/")
        .filter(|_| !path.contains("..") && !path.contains('%'))
        .ok_or_else(|| {
            ExtError::Invalid("path must be a plain REST API path starting with /api/v1/".into())
        })?;
    let segments: Vec<&str> = rest.split('/').collect();
    if segments[0] == "plugin-ui" {
        return Err(ExtError::Invalid("plugin UI files are not an API".into()));
    }
    Ok(segments)
}

/// Impact of the request; `Err` = it must not run on a user's behalf at all.
pub async fn of_request(
    state: &AppState,
    user: Uuid,
    method: &Method,
    uri: &Uri,
    body: Option<&Value>,
) -> ExtResult<Impact> {
    let segments = segments(uri)?;
    if let ["plugin-pages", plugin, _, "call"] = segments.as_slice() {
        let name = body
            .and_then(|b| b.get("method"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if DELETING.iter().any(|w| name.contains(w)) {
            return Err(ExtError::Invalid(format!(
                "\"{name}\" deletes through the page of the plugin {plugin}; the user does that on that page"
            )));
        }
    }
    if *method != Method::DELETE {
        return Ok(Impact {
            deletes: 0,
            from_disk: false,
        });
    }
    let flag = |name: &str| {
        Query::<Vec<(String, String)>>::try_from_uri(uri)
            .is_ok_and(|Query(q)| q.iter().any(|(k, v)| k == name && v == "true"))
    };
    let id = |raw: &str| raw.parse::<Uuid>().map_err(|_| ExtError::NotFound);
    let db = state.db();
    let mut from_disk = false;
    let deletes = match segments.as_slice() {
        ["admin", "items", item] => {
            let (titles, versions) = impact::of_item(db, id(item)?)
                .await
                .map_err(|e| ExtError::Other(e.to_string()))?;
            u64::try_from(titles.max(versions)).unwrap_or(0)
        }
        ["admin", "files", _] => {
            from_disk = flag("delete_from_disk");
            1
        }
        ["admin", "roots", root] => count(impact::of_root(db, id(root)?).await)?,
        ["admin", "users", account] | ["profiles", account] => {
            count(impact::of_user(db, id(account)?).await)?
        }
        ["lists", list] => count(impact::of_list(db, id(list)?).await)?,
        ["me", "notifications"] => count(impact::of_notifications(db, user).await)?,
        _ => body.map_or(0, longest_list) as u64,
    };
    Ok(Impact {
        deletes: deletes.max(1),
        from_disk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_api_paths() {
        let ok = |p: &str| segments(&p.parse().unwrap()).is_ok();
        assert!(ok("/api/v1/admin/items/1?x=%20"));
        assert!(!ok("/api/v1/plugin-pages/%61ssistant/chat/call"));
        assert!(!ok("/api/v1/../x"));
        assert!(!ok("/api/v1/plugin-ui/x/y/z"));
        assert!(!ok("/health"));
    }

    #[test]
    fn lists_are_counted_at_any_depth() {
        assert_eq!(
            longest_list(&serde_json::json!({ "a": [{ "b": [1, 2, 3] }] })),
            3
        );
    }
}
