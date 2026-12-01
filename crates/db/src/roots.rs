//! Storage roots.

use sqlx::{FromRow, MySqlExecutor};
use time::OffsetDateTime;
use uuid::Uuid;

#[derive(Debug, Clone, FromRow)]
pub struct RootRow {
    pub id: Uuid,
    pub name: String,
    pub mount_path: String,
    pub writable: bool,
    pub active: bool,
    pub scan_enabled: bool,
    pub watch_enabled: bool,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
    /// Folders skipped by the scan and change watching (relative paths).
    pub excluded_paths: sqlx::types::Json<Vec<String>>,
}

const COLUMNS: &str = "SELECT id, name, mount_path, writable, active, scan_enabled, watch_enabled, created_at, updated_at, excluded_paths FROM storage_roots";

pub struct NewRoot<'a> {
    pub id: Uuid,
    pub excluded_paths: &'a [String],
    pub name: &'a str,
    pub mount_path: &'a str,
    pub writable: bool,
    pub scan_enabled: bool,
    pub watch_enabled: bool,
    pub now: OffsetDateTime,
}

pub async fn insert(db: impl MySqlExecutor<'_>, r: &NewRoot<'_>) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO storage_roots (id, name, mount_path, writable, scan_enabled, watch_enabled, created_at, updated_at, excluded_paths)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(r.id)
    .bind(r.name)
    .bind(r.mount_path)
    .bind(r.writable)
    .bind(r.scan_enabled)
    .bind(r.watch_enabled)
    .bind(r.now)
    .bind(r.now)
    .bind(sqlx::types::Json(r.excluded_paths))
    .execute(db)
    .await?;
    Ok(())
}

pub async fn list(db: impl MySqlExecutor<'_>) -> sqlx::Result<Vec<RootRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{COLUMNS} ORDER BY name")))
        .fetch_all(db)
        .await
}

pub async fn get(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<Option<RootRow>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!("{COLUMNS} WHERE id = ?")))
        .bind(id)
        .fetch_optional(db)
        .await
}

pub async fn update(db: impl MySqlExecutor<'_>, r: &RootRow) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE storage_roots SET name = ?, mount_path = ?, writable = ?, active = ?, scan_enabled = ?,
         watch_enabled = ?, updated_at = ?, excluded_paths = ? WHERE id = ?",
    )
    .bind(&r.name)
    .bind(&r.mount_path)
    .bind(r.writable)
    .bind(r.active)
    .bind(r.scan_enabled)
    .bind(r.watch_enabled)
    .bind(r.updated_at)
    .bind(&r.excluded_paths)
    .bind(r.id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn delete(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM storage_roots WHERE id = ?")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

/// Number of library files, missing files and pending scan findings per root.
#[derive(Debug, Clone, Copy, Default, FromRow)]
pub struct RootCounts {
    pub files: i64,
    pub missing: i64,
    pub pending: i64,
}

pub async fn counts(db: &sqlx::MySqlPool) -> sqlx::Result<Vec<(Uuid, RootCounts)>> {
    let rows: Vec<(Uuid, i64, i64)> = sqlx::query_as(
        "SELECT root_id, COUNT(*), CAST(SUM(status = 'missing') AS SIGNED) FROM media_files
         WHERE root_id IS NOT NULL GROUP BY root_id",
    )
    .fetch_all(db)
    .await?;
    let mut out: std::collections::HashMap<Uuid, RootCounts> = rows
        .into_iter()
        .map(|(id, files, missing)| {
            (
                id,
                RootCounts {
                    files,
                    missing,
                    pending: 0,
                },
            )
        })
        .collect();
    let pending: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT root_id, COUNT(*) FROM pending_files WHERE NOT dismissed GROUP BY root_id",
    )
    .fetch_all(db)
    .await?;
    for (id, count) in pending {
        out.entry(id).or_default().pending = count;
    }
    Ok(out.into_iter().collect())
}

/// Does the root have any files in the library or in the approval queue?
pub async fn has_files(db: impl MySqlExecutor<'_>, id: Uuid) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM media_files WHERE root_id = ?)
             OR EXISTS(SELECT 1 FROM external_tracks WHERE root_id = ?)",
    )
    .bind(id)
    .bind(id)
    .fetch_one(db)
    .await
}

fn like_prefix(dir: &str) -> String {
    let escaped = dir
        .trim_end_matches('/')
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("{escaped}/%")
}

/// Library file in a root: the version and its title.
#[derive(Debug, Clone, FromRow)]
pub struct LibraryFile {
    pub rel_path: String,
    pub file_id: Uuid,
    pub item_id: Uuid,
    pub title: String,
}

/// Library versions directly in a directory (`dir` empty = the root) or the given file.
pub async fn library_files_in(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    dir: &str,
) -> sqlx::Result<Vec<LibraryFile>> {
    let mut q = sqlx::QueryBuilder::new(
        "SELECT f.rel_path, f.id AS file_id, i.id AS item_id, i.title FROM media_files f
         JOIN media_items i ON i.id = f.media_item_id WHERE f.root_id = ",
    );
    q.push_bind(root_id);
    if !dir.is_empty() {
        q.push(" AND (f.rel_path = ")
            .push_bind(dir.trim_end_matches('/').to_owned())
            .push(" OR f.rel_path LIKE ")
            .push_bind(like_prefix(dir))
            .push(")");
    }
    q.build_query_as().fetch_all(db).await
}

/// Is the file, or anything under the folder, a version in the library?
pub async fn has_library_files_at(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    path: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM media_files WHERE root_id = ? AND (rel_path = ? OR rel_path LIKE ?))",
    )
    .bind(root_id)
    .bind(path)
    .bind(like_prefix(path))
    .fetch_one(db)
    .await
}

/// Before a file or folder is deleted from disk, removes title versions and external tracks at that path
/// (like removing a version in administration). Returns the items that lost versions.
pub async fn remove_library_paths(
    db: &mut sqlx::MySqlConnection,
    root_id: Uuid,
    path: &str,
) -> sqlx::Result<Vec<Uuid>> {
    let path = path.trim_end_matches('/');
    let items: Vec<Uuid> = sqlx::query_scalar(
        "SELECT DISTINCT media_item_id FROM media_files
         WHERE root_id = ? AND (rel_path = ? OR rel_path LIKE ?)",
    )
    .bind(root_id)
    .bind(path)
    .bind(like_prefix(path))
    .fetch_all(&mut *db)
    .await?;
    // version tracks go away by cascade, here only the track files (subtitles next to the video) of other versions
    sqlx::query("DELETE FROM external_tracks WHERE root_id = ? AND (path = ? OR path LIKE ?)")
        .bind(root_id)
        .bind(path)
        .bind(like_prefix(path))
        .execute(&mut *db)
        .await?;
    sqlx::query("DELETE FROM media_files WHERE root_id = ? AND (rel_path = ? OR rel_path LIKE ?)")
        .bind(root_id)
        .bind(path)
        .bind(like_prefix(path))
        .execute(&mut *db)
        .await?;
    Ok(items)
}

/// After a file or folder move, rewrites the paths of versions and external tracks (same prefix).
pub async fn move_library_paths(
    db: &mut sqlx::MySqlConnection,
    from_root: Uuid,
    from: &str,
    to_root: Uuid,
    to: &str,
) -> sqlx::Result<u64> {
    let from = from.trim_end_matches('/');
    let to = to.trim_end_matches('/');
    // character length of the prefix + 1 = the first character of the rest of the path
    let rest_from = from.chars().count() as i64 + 1;
    // a copy between disks takes a while: change watching may have meanwhile created the new files in the target as
    // other versions; those yield to the moved ones (otherwise the path rewrite would hit the unique path)
    sqlx::query(
        "DELETE t FROM media_files t
         JOIN media_files s ON s.root_id = ? AND (s.rel_path = ? OR s.rel_path LIKE ?)
         WHERE t.root_id = ? AND t.id <> s.id
           AND t.rel_path = CONCAT(?, SUBSTRING(s.rel_path, ?))",
    )
    .bind(from_root)
    .bind(from)
    .bind(like_prefix(from))
    .bind(to_root)
    .bind(to)
    .bind(rest_from)
    .execute(&mut *db)
    .await?;
    let files = sqlx::query(
        "UPDATE media_files SET root_id = ?, rel_path = CONCAT(?, SUBSTRING(rel_path, ?))
         WHERE root_id = ? AND (rel_path = ? OR rel_path LIKE ?)",
    )
    .bind(to_root)
    .bind(to)
    .bind(rest_from)
    .bind(from_root)
    .bind(from)
    .bind(like_prefix(from))
    .execute(&mut *db)
    .await?
    .rows_affected();
    sqlx::query(
        "UPDATE external_tracks SET root_id = ?, path = CONCAT(?, SUBSTRING(path, ?))
         WHERE root_id = ? AND (path = ? OR path LIKE ?)",
    )
    .bind(to_root)
    .bind(to)
    .bind(rest_from)
    .bind(from_root)
    .bind(from)
    .bind(like_prefix(from))
    .execute(&mut *db)
    .await?;
    Ok(files)
}

/// Files of a title (movie, or episodes of a series) in a root: path and season number (`None` for a movie).
/// Used to recognize the title and season folder when moving into the library.
pub async fn title_files_on_root(
    db: impl sqlx::MySqlExecutor<'_>,
    root_id: Uuid,
    title_id: Uuid,
) -> sqlx::Result<Vec<(String, Option<i16>)>> {
    sqlx::query_as(
        "SELECT f.rel_path, COALESCE(e.season_number, se.season_number) FROM media_files f
         JOIN media_items e ON e.id = f.media_item_id
         LEFT JOIN media_items se ON se.id = e.parent_id
         WHERE f.root_id = ? AND f.rel_path IS NOT NULL
           AND (e.id = ? OR e.parent_id = ? OR se.parent_id = ?)",
    )
    .bind(root_id)
    .bind(title_id)
    .bind(title_id)
    .bind(title_id)
    .fetch_all(db)
    .await
}

/// Root where the title (movie, or series episodes) has the most files.
pub async fn title_root(
    db: impl sqlx::MySqlExecutor<'_>,
    title_id: Uuid,
) -> sqlx::Result<Option<Uuid>> {
    sqlx::query_scalar(
        "SELECT f.root_id FROM media_files f
         JOIN media_items e ON e.id = f.media_item_id
         LEFT JOIN media_items se ON se.id = e.parent_id
         WHERE f.root_id IS NOT NULL AND (e.id = ? OR e.parent_id = ? OR se.parent_id = ?)
         GROUP BY f.root_id ORDER BY COUNT(*) DESC LIMIT 1",
    )
    .bind(title_id)
    .bind(title_id)
    .bind(title_id)
    .fetch_optional(db)
    .await
}

/// Most common first-level folder of files of the given kind (`movie`, `episode`) in a root
/// (`Movies`, `Shows`…): where a new title belongs.
pub async fn top_folder(
    db: impl sqlx::MySqlExecutor<'_>,
    root_id: Uuid,
    kind: &str,
) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar(
        "SELECT SUBSTRING_INDEX(f.rel_path, '/', 1) AS top FROM media_files f
         JOIN media_items i ON i.id = f.media_item_id
         WHERE f.root_id = ? AND i.kind = ? AND f.rel_path LIKE '%/%'
         GROUP BY top ORDER BY COUNT(*) DESC LIMIT 1",
    )
    .bind(root_id)
    .bind(kind)
    .fetch_optional(db)
    .await
}

/// Versions marked as missing at or under the path (`id`, `media_item_id`, `rel_path`):
/// after a move, change watching may have marked them when the original vanished (copy between disks).
pub async fn missing_under(
    db: impl sqlx::MySqlExecutor<'_>,
    root_id: Uuid,
    path: &str,
) -> sqlx::Result<Vec<(Uuid, Uuid, String)>> {
    let path = path.trim_end_matches('/');
    sqlx::query_as(
        "SELECT id, media_item_id, rel_path FROM media_files
         WHERE root_id = ? AND status = 'missing' AND (rel_path = ? OR rel_path LIKE ?)",
    )
    .bind(root_id)
    .bind(path)
    .bind(like_prefix(path))
    .fetch_all(db)
    .await
}

/// Found files (awaiting approval) at or under the path that are already in the library – after a move
/// change watching may have created them while copying was in progress. Other findings stay.
pub async fn delete_pending_under(
    db: impl sqlx::MySqlExecutor<'_>,
    root_id: Uuid,
    path: &str,
) -> sqlx::Result<u64> {
    let path = path.trim_end_matches('/');
    Ok(sqlx::query(
        "DELETE p FROM pending_files p
         JOIN media_files f ON f.root_id = p.root_id AND f.rel_path = p.rel_path
         WHERE p.root_id = ? AND (p.rel_path = ? OR p.rel_path LIKE ?)",
    )
    .bind(root_id)
    .bind(path)
    .bind(like_prefix(path))
    .execute(db)
    .await?
    .rows_affected())
}

/// Relative paths of library files under the given root directory (for the `in_library` flag).
/// Movie or series that library files in a folder belong to.
#[derive(Debug, Clone, FromRow)]
pub struct TitleInFolder {
    pub id: Uuid,
    /// `movie` or `series`.
    pub kind: String,
    pub tmdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    pub year: Option<i16>,
    /// Metadata source of the title (`None` = TMDB) and the title ID there from the external ID table
    /// (for sources other than TMDB and IMDb).
    pub metadata_source: Option<String>,
    pub source_ref: Option<String>,
}

/// Titles (movies, series) of library files under folder `dir` of a root; episodes count
/// toward their series. At most `limit` (it is enough to know whether the title is the only one).
pub async fn titles_under(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    dir: &str,
    limit: u32,
) -> sqlx::Result<Vec<TitleInFolder>> {
    sqlx::query_as(
        "SELECT DISTINCT t.id, t.kind, t.tmdb_id, t.imdb_id, t.year, t.metadata_source,
                e.external_id AS source_ref
         FROM media_files f
         JOIN media_items i ON i.id = f.media_item_id
         LEFT JOIN media_items p1 ON p1.id = i.parent_id
         LEFT JOIN media_items p2 ON p2.id = p1.parent_id
         JOIN media_items t ON t.id = CASE
             WHEN i.kind IN ('movie', 'series') THEN i.id
             WHEN p1.kind = 'series' THEN p1.id
             ELSE p2.id END
         LEFT JOIN media_item_external_ids e
             ON e.media_item_id = t.id AND e.provider = t.metadata_source
         WHERE f.root_id = ? AND f.rel_path LIKE ? AND t.kind IN ('movie', 'series')
         LIMIT ?",
    )
    .bind(root_id)
    .bind(like_prefix(dir))
    .bind(limit)
    .fetch_all(db)
    .await
}

pub async fn library_paths_under(
    db: impl MySqlExecutor<'_>,
    root_id: Uuid,
    dir: &str,
) -> sqlx::Result<Vec<String>> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{}/", dir.trim_end_matches('/'))
    };
    let escaped = prefix
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    sqlx::query_scalar("SELECT rel_path FROM media_files WHERE root_id = ? AND rel_path LIKE ?")
        .bind(root_id)
        .bind(format!("{escaped}%"))
        .fetch_all(db)
        .await
}
