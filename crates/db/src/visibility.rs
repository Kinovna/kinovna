//! Title visibility by role content restriction: only selected roots or storage folders
//! and the highest age rating. The condition is added to item queries (table alias
//! `media_items`), so it applies equally to the library, search, detail, episodes and rows.

use serde::{Deserialize, Serialize};
use sqlx::{MySql, MySqlExecutor, QueryBuilder};
use uuid::Uuid;

use crate::items::escape_like;
use crate::profiles::{Restriction, push_locked};

/// Allowed storage location: a whole root (`path` empty) or a folder in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Location {
    pub root_id: Uuid,
    /// Relative folder path without slashes at the ends (`Anime`, `Movies/Pohádky`), `""` = the whole root.
    #[serde(default)]
    pub path: String,
}

impl Location {
    /// Normalized path (slashes, without `.`), `None` = invalid (`..`).
    pub fn normalized(root_id: Uuid, path: &str) -> Option<Self> {
        let parts: Vec<&str> = path
            .split(['/', '\\'])
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        if parts.contains(&"..") {
            return None;
        }
        Some(Self {
            root_id,
            path: parts.join("/"),
        })
    }
}

/// What the role sees from the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Visibility {
    /// `None` = the whole library.
    pub locations: Option<Vec<Location>>,
    /// Highest allowed age (`None` = no restriction).
    pub max_age: Option<u8>,
    /// Titles without a rating may be seen under an age restriction.
    pub allow_unrated: bool,
    /// Profile that hides titles locked by its parental lock (`None` = locked titles are shown with a lock).
    pub hidden_locks: Option<HiddenLocks>,
}

/// Parental lock of a profile whose locked titles are left out (`Restriction::hide_locked`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenLocks {
    pub user_id: Uuid,
    pub restriction: Restriction,
    /// Request time: PIN unlocks valid at this moment make a title visible.
    pub now: time::OffsetDateTime,
}

impl Default for Visibility {
    fn default() -> Self {
        Self::all()
    }
}

impl Visibility {
    pub fn all() -> Self {
        Self {
            locations: None,
            max_age: None,
            allow_unrated: true,
            hidden_locks: None,
        }
    }

    pub fn is_all(&self) -> bool {
        self.locations.is_none() && self.max_age.is_none() && self.hidden_locks.is_none()
    }
}

/// SQL expression with the ID of the title (movie or series) that item `alias` belongs to: a season
/// and an episode belong to the series, a movie and a series to themselves. Only the title has the rating and flags.
pub(crate) fn root_title_sql(alias: &str) -> String {
    format!(
        "CASE {alias}.kind
           WHEN 'episode' THEN COALESCE((SELECT vs.parent_id FROM media_items vs
             WHERE vs.id = {alias}.parent_id AND vs.kind = 'season'), {alias}.parent_id)
           WHEN 'season' THEN {alias}.parent_id ELSE {alias}.id END"
    )
}

/// Adds ` AND (…)` with the restriction for item `alias` to a query (nothing when the role sees everything).
pub fn push_condition(q: &mut QueryBuilder<MySql>, v: &Visibility, alias: &str) {
    if v.is_all() {
        return;
    }
    q.push(" AND (1 = 1");
    if let Some(locations) = &v.locations {
        // file of the item, its episodes (season) or the series episodes in the allowed location
        q.push(format!(
            " AND EXISTS (SELECT 1 FROM media_files vf
               JOIN media_items ve ON ve.id = vf.media_item_id
               LEFT JOIN media_items vp ON vp.id = ve.parent_id
               WHERE (ve.id = {alias}.id OR ve.parent_id = {alias}.id OR vp.parent_id = {alias}.id)
               AND (1 = 0"
        ));
        for l in locations {
            let like = if l.path.is_empty() {
                "%".to_owned()
            } else {
                format!("{}/%", escape_like(&l.path))
            };
            q.push(" OR (vf.root_id = ")
                .push_bind(l.root_id)
                .push(" AND vf.rel_path LIKE ")
                .push_bind(like)
                .push(")");
        }
        q.push("))");
    }
    if let Some(max) = v.max_age {
        // the rating belongs to a movie or series; a season and an episode inherit it
        q.push(format!(
            " AND COALESCE((SELECT vr.age_rating FROM media_items vr WHERE vr.id = {}), ",
            root_title_sql(alias)
        ))
        .push_bind(if v.allow_unrated { 0u8 } else { u8::MAX })
        .push(") <= ")
        .push_bind(max);
    }
    if let Some(h) = &v.hidden_locks {
        q.push(format!(
            " AND NOT EXISTS (SELECT 1 FROM media_items vt WHERE vt.id = {} AND ",
            root_title_sql(alias)
        ));
        push_locked(q, "vt", h.user_id, &h.restriction, h.now);
        q.push(")");
    }
    q.push(")");
}

/// Which of the items the role sees (in the order of `ids`).
pub async fn visible_ids(
    db: impl MySqlExecutor<'_>,
    ids: &[Uuid],
    v: &Visibility,
) -> sqlx::Result<Vec<Uuid>> {
    if ids.is_empty() || v.is_all() {
        return Ok(ids.to_vec());
    }
    let mut q = QueryBuilder::new("SELECT i.id FROM media_items i WHERE i.id IN (");
    let mut sep = q.separated(", ");
    for id in ids {
        sep.push_bind(*id);
    }
    q.push(")");
    push_condition(&mut q, v, "i");
    let visible: Vec<Uuid> = q.build_query_scalar().fetch_all(db).await?;
    Ok(ids
        .iter()
        .copied()
        .filter(|id| visible.contains(id))
        .collect())
}

/// Does the role see the item?
pub async fn is_visible(
    db: impl MySqlExecutor<'_>,
    id: Uuid,
    v: &Visibility,
) -> sqlx::Result<bool> {
    Ok(!visible_ids(db, &[id], v).await?.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn location_paths_are_normalized() {
        let root = Uuid::nil();
        assert_eq!(Location::normalized(root, "/Anime/").unwrap().path, "Anime");
        assert_eq!(
            Location::normalized(root, "Movies\\Pohádky").unwrap().path,
            "Movies/Pohádky"
        );
        assert_eq!(Location::normalized(root, "").unwrap().path, "");
        assert!(Location::normalized(root, "Anime/../Adult").is_none());
        assert!(Visibility::all().is_all());
    }
}
