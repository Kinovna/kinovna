//! Import into the library on behalf of a plugin (`host.library.import`, permission `library.import`):
//! a title from TMDB (or an existing one), a file from a storage root is analyzed and added as a version
//! of a movie or episode through the same flow as a manual addition (`analyze_sources` + `commit_sources`).
//! External subtitles and audio next to the file are attached, suggested forced subtitles are confirmed.
//! Users for matching with accounts in another service (`host.users.list`, permission `users.read`).

use kinovna_db::files as db_files;
use kinovna_db::items::{self, ItemRow};
use kinovna_db::roots;
use kinovna_db::users;
use kinovna_domain::paths::split_rel_path;
use kinovna_extensions::import::{
    ImportOutcome, ImportRequest, ImportStatus, LibraryImport, UserDirectory, UserSummary,
};
use kinovna_extensions::types::ItemKind;
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::routes::admin_sources::{
    CommitRequest, CommitSource, ExternalInput, SourceInput, analyze_sources, commit_sources,
};
use crate::services::library;
use crate::services::library_host::HostLibrary;
use crate::state::AppState;

pub struct HostImport(pub AppState);

/// How many times to retry an import after a database deadlock.
const DEADLOCK_RETRIES: u32 = 4;

/// The error is a deadlock or an expired lock in the database (MariaDB 1213, 1205): repeat the transaction.
pub(crate) fn is_deadlock(err: &AppError) -> bool {
    let AppError::Internal(inner) = err else {
        return false;
    };
    let mut source: Option<&(dyn std::error::Error + 'static)> = Some(inner.as_ref());
    while let Some(e) = source {
        if let Some(sqlx::Error::Database(db)) = e.downcast_ref::<sqlx::Error>()
            && matches!(db.code().as_deref(), Some("40001") | Some("HY000"))
            && (db.message().contains("Deadlock") || db.message().contains("Lock wait timeout"))
        {
            return true;
        }
        source = e.source();
    }
    false
}

/// Episode of a series by season and episode number (also with continuous numbering, `pick_episode`).
pub(crate) async fn find_episode(
    state: &AppState,
    series: &ItemRow,
    season: u16,
    episode: u16,
) -> AppResult<Option<ItemRow>> {
    let episodes = items::episodes_of_series(state.db(), series.id).await?;
    Ok(library::pick_episode(&episodes, season as i16, episode as i16).cloned())
}

/// The single episode of a series aired on the days `from`–`to`.
async fn aired_once(
    state: &AppState,
    series: &ItemRow,
    from: time::Date,
    to: time::Date,
) -> AppResult<Option<ItemRow>> {
    match items::episodes_aired(state.db(), series.id, from, to)
        .await?
        .as_slice()
    {
        [(id, _)] => Ok(items::get(state.db(), *id).await?),
        _ => Ok(None),
    }
}

/// Episode for a file from a source that may number differently (Jellyfin by TVDB): first by
/// air date (the only episode that day), then by season and number, finally by date ±1 day
/// (time zones, premiere elsewhere). An ambiguous date (a whole season released at once) does not decide.
pub(crate) async fn locate_episode(
    state: &AppState,
    series: &ItemRow,
    season: u16,
    number: u16,
    aired: Option<time::Date>,
) -> AppResult<Option<ItemRow>> {
    if let Some(day) = aired
        && let Some(e) = aired_once(state, series, day, day).await?
    {
        return Ok(Some(e));
    }
    if let Some(e) = find_episode(state, series, season, number).await? {
        return Ok(Some(e));
    }
    let Some(day) = aired else {
        return Ok(None);
    };
    let (Some(before), Some(after)) = (day.previous_day(), day.next_day()) else {
        return Ok(None);
    };
    aired_once(state, series, before, after).await
}

/// Refresh metadata because of a missing episode? With a date only when the metadata does not have air dates
/// yet or the episode is newer than the last known one (otherwise it would be refreshed
/// for every file again).
async fn needs_refresh(
    state: &AppState,
    series: &ItemRow,
    aired: Option<time::Date>,
) -> AppResult<bool> {
    let Some(day) = aired else {
        return Ok(true);
    };
    Ok(match items::last_air_date(state.db(), series.id).await? {
        Some(last) => day > last,
        None => true,
    })
}

impl HostImport {
    /// Movie or series the item belongs to.
    async fn title_of(&self, item: ItemRow) -> ExtResult<ItemRow> {
        if item.kind != "episode" && item.kind != "season" {
            return Ok(item);
        }
        Ok(HostLibrary(self.0.clone())
            .series_of(&item)
            .await?
            .unwrap_or(item))
    }

    /// The file is already in the library (same root and path).
    async fn existing(&self, root_id: Uuid, rel_path: &str) -> ExtResult<Option<ImportOutcome>> {
        let db = self.0.db();
        let Some(file_id) = db_files::find_local(db, root_id, rel_path)
            .await
            .map_err(|e| AppError::from(e).into_ext())?
        else {
            return Ok(None);
        };
        let file = db_files::file(db, file_id)
            .await
            .map_err(|e| AppError::from(e).into_ext())?
            .ok_or(ExtError::NotFound)?;
        let item = items::get(db, file.media_item_id)
            .await
            .map_err(|e| AppError::from(e).into_ext())?
            .ok_or(ExtError::NotFound)?;
        let item_id = item.id;
        let title = self.title_of(item).await?;
        Ok(Some(ImportOutcome {
            status: ImportStatus::Exists,
            title_id: title.id,
            item_id,
            file_id,
            created_title: false,
        }))
    }

    async fn run(&self, origin: &str, req: ImportRequest) -> AppResult<ImportOutcome> {
        let state = &self.0;
        let rel_path = split_rel_path(&req.rel_path)
            .map_err(|e| AppError::field("rel_path", e.to_string()))?
            .join("/");
        let root = roots::get(state.db(), req.root_id)
            .await?
            .filter(|r| r.active)
            .ok_or_else(|| {
                AppError::field("root_id", "storage root does not exist or is inactive")
            })?;
        if let Some(found) = self.existing(root.id, &rel_path).await.map_err(from_ext)? {
            return Ok(found);
        }
        let episode = match req.kind {
            ItemKind::Movie => None,
            ItemKind::Series => match (req.season, req.episode) {
                (Some(s), Some(e)) => Some((s, e)),
                _ => {
                    return Err(AppError::field(
                        "episode",
                        "season and episode are required",
                    ));
                }
            },
            _ => return Err(AppError::field("kind", "allowed values: movie, series")),
        };
        let source = match (&req.provider, &req.external_id) {
            (Some(provider), Some(id)) if !id.trim().is_empty() => {
                kinovna_extensions::types::ExternalId {
                    provider: provider.clone(),
                    kind: req.kind,
                    id: id.trim().to_owned(),
                }
            }
            _ => library::tmdb_ref(
                req.kind,
                i32::try_from(req.tmdb_id)
                    .map_err(|_| AppError::field("tmdb_id", "invalid TMDB ID"))?,
            ),
        };
        let (title, created_title) = library::create_from_source(state, &source, None).await?;
        let target = match episode {
            None => title.clone(),
            Some((season, number)) => {
                let aired = library::air_date(req.air_date.as_deref());
                let found = match locate_episode(state, &title, season, number, aired).await? {
                    Some(e) => Some(e),
                    // a new episode that the series metadata does not know yet (or the metadata does not
                    // have air dates yet)
                    None if !created_title && needs_refresh(state, &title, aired).await? => {
                        library::refresh(state, title.id).await?;
                        locate_episode(state, &title, season, number, aired).await?
                    }
                    None => None,
                };
                found.ok_or_else(|| {
                    AppError::field(
                        "episode",
                        format!(
                            "S{season:02}E{number:02} is not in the TMDB metadata of this series"
                        ),
                    )
                })?
            }
        };

        let preview = analyze_sources(
            state,
            None,
            &title,
            vec![SourceInput::Local {
                root_id: root.id,
                rel_path: rel_path.clone(),
                transform: None,
            }],
        )
        .await?
        .into_iter()
        .next()
        .ok_or(AppError::NotFound)?;
        let Some(preview_id) = preview.preview_id.filter(|_| preview.ok) else {
            return Err(AppError::BadRequest(
                preview.error.unwrap_or_else(|| "analysis failed".into()),
            ));
        };
        let external_tracks = preview
            .external_tracks
            .iter()
            .map(|t| ExternalInput::Local {
                root_id: t.root_id,
                rel_path: t.rel_path.clone(),
                language: t.language.clone(),
                forced: t.is_forced,
                title: None,
            })
            .collect();
        let request = CommitRequest {
            sources: vec![CommitSource {
                preview_id,
                target_item_id: Some(target.id),
                label: req.label.clone(),
                external_tracks,
                generate_compat_audio: false,
                forced_streams: preview.suggested_forced.clone(),
            }],
            lock_metadata: None,
            // a plugin import leaves the file where it is (the plugin handles moves itself, e.g. Autopilot)
            move_to_root: None,
        };
        let committed = match commit_sources(state, None, &title, &request).await {
            Ok(c) => c,
            Err(e) => {
                state.previews().remove(preview_id);
                // concurrent import of the same file (conflict or unique key in the database):
                // the file is already in the library
                if let Some(found) = self.existing(root.id, &rel_path).await.map_err(from_ext)? {
                    return Ok(found);
                }
                return Err(e);
            }
        };
        let file = committed.into_iter().next().ok_or(AppError::NotFound)?;
        tracing::info!(
            plugin = origin,
            title = %title.title,
            file = %file.file_id,
            path = %rel_path,
            "plugin imported file into library"
        );
        Ok(ImportOutcome {
            status: ImportStatus::Added,
            title_id: title.id,
            item_id: file.item_id,
            file_id: file.file_id,
            created_title,
        })
    }
}

fn from_ext(err: ExtError) -> AppError {
    match err {
        ExtError::NotFound => AppError::NotFound,
        other => AppError::Unavailable(other.to_string()),
    }
}

#[async_trait]
impl LibraryImport for HostImport {
    /// Concurrent imports (different titles) occasionally deadlock in the database: MariaDB aborts the transaction
    /// (deadlock) and it is right to repeat it. The import is repeatable (the title and file are found).
    async fn import(&self, origin: &str, request: ImportRequest) -> ExtResult<ImportOutcome> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.run(origin, request.clone()).await {
                Err(err) if attempt < DEADLOCK_RETRIES && is_deadlock(&err) => {
                    tracing::debug!(attempt, "library import deadlock, retrying");
                    tokio::time::sleep(std::time::Duration::from_millis(200 * attempt as u64))
                        .await;
                }
                result => return result.map_err(AppError::into_ext),
            }
        }
    }
}

#[async_trait]
impl UserDirectory for HostImport {
    async fn users(&self) -> ExtResult<Vec<UserSummary>> {
        Ok(users::list(self.0.db())
            .await
            .map_err(|e| AppError::from(e).into_ext())?
            .into_iter()
            .map(|u| UserSummary {
                id: u.id,
                username: u.username,
                disabled: u.disabled,
                owner_id: u.owner_id,
                access_until: u.access_until,
            })
            .collect())
    }

    async fn set_access(&self, user_id: Uuid, until: Option<OffsetDateTime>) -> ExtResult<()> {
        let ext = |e: sqlx::Error| AppError::from(e).into_ext();
        let user = users::get(self.0.db(), user_id)
            .await
            .map_err(ext)?
            .ok_or(ExtError::NotFound)?;
        // the profile is controlled by its account
        let account = user.owner_id.unwrap_or(user.id);
        users::set_access_until(self.0.db(), account, until)
            .await
            .map_err(ext)?;
        tracing::info!(user = %user.username, until = ?until, "user access changed by a plugin");
        Ok(())
    }
}
