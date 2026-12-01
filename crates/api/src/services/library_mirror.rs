//! 1:1 copy of a library from another server (`host.library.mirror`, permission `library.import`):
//! title, season, episode and file exactly as in the source (Jellyfin) — numbering, names, descriptions,
//! dates, images and file tracks. Nothing is matched via TMDB and the file is not analyzed.
//!
//! Items are recognized by the source ID (an external ID with the provider = the plugin ID); a title
//! that is already in the library (same TMDB or IMDb ID) is taken over with its files. A taken-over title
//! has `metadata_source` = the source: a TMDB refresh does not change it and TMDB translations are deleted (the texts
//! come from the source). Manually locked metadata is not overwritten.
//!
//! What the source itself did not recognize (a title without TMDB, IMDb and TVDB ID) is not copied as a bare title:
//! the file gets the scan rules (`AutoImport`: another version of a title in the same folder, an unambiguous
//! match on TMDB), otherwise it goes to Found files.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use kinovna_db::files as db_files;
use kinovna_db::items::{self, ItemRow};
use kinovna_db::media::{self as db_media, NewFile};
use kinovna_db::{external_ids, pending, roots, translations};
use kinovna_domain::paths::split_rel_path;
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::mirror::{
    LibraryMirror, MirrorFile, MirrorImage, MirrorMeta, MirrorOutcome, MirrorRequest, MirrorStatus,
    MirrorStream, MirrorTitle,
};
use kinovna_extensions::types::ItemKind;
use kinovna_extensions::{ExtResult, async_trait};
use kinovna_media::analysis::summary::summarize;
use kinovna_media::analysis::{Analysis, HdrFormat, Spatial, StreamInfo, StreamKind, lang};
use serde_json::json;
use sqlx::types::Json;
use time::OffsetDateTime;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::routes::admin_sources::{ExternalInput, find_external, prepare_external, suggest_label};
use crate::services::auto_import::AutoImport;
use crate::services::library::{self, kind_str, new_item, sort_title};
use crate::services::library_import::{HostImport, is_deadlock};
use crate::services::scan::{Handled, Suggestions, handle_found};
use crate::services::{analysis, images, sources};
use crate::state::AppState;

/// How many times to retry the takeover after a database deadlock.
const DEADLOCK_RETRIES: u32 = 4;
/// Last saved item data (ID → fingerprint): the title and season are not saved again for every episode
/// when they have not changed at the source.
static STORED: LazyLock<std::sync::Mutex<std::collections::HashMap<Uuid, u64>>> =
    LazyLock::new(Default::default);
/// Maximum number of items in the fingerprint memory (then the memory is cleared).
const STORED_MAX: usize = 50_000;

fn meta_hash(meta: &MirrorMeta, extra: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(meta)
        .unwrap_or_default()
        .hash(&mut hasher);
    extra.hash(&mut hasher);
    hasher.finish()
}

/// Images from the source are downloaded in the background, at most this many at once.
static IMAGE_DOWNLOADS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(4)));

/// The source recognized the title: it has an ID at TMDB, IMDb, TVDB or at some metadata source
/// (built-in or from a plugin).
fn identified(state: &AppState, title: &MirrorTitle) -> bool {
    title.external_ids.iter().any(|(provider, id)| {
        let provider = provider.to_ascii_lowercase();
        !id.trim().is_empty()
            && (matches!(provider.as_str(), "tmdb" | "imdb" | "tvdb")
                || state.extensions().metadata_provider(&provider).is_some())
    })
}

/// Data from the source into the item (locked metadata stays).
fn apply_meta(row: &mut ItemRow, meta: &MirrorMeta, now: OffsetDateTime) {
    if row.metadata_locked {
        return;
    }
    let title = meta.title.trim();
    if !title.is_empty() {
        row.title = title.chars().take(512).collect();
        row.sort_title = Some(sort_title(&row.title));
    }
    row.original_title = meta.original_title.clone().filter(|t| !t.trim().is_empty());
    row.overview = meta.overview.clone().filter(|t| !t.trim().is_empty());
    let aired = library::air_date(meta.air_date.as_deref());
    row.year = meta
        .year
        .map(|y| y as i16)
        .or_else(|| aired.map(|d| d.year() as i16));
    if !meta.genres.is_empty() {
        row.genres = Some(Json(meta.genres.clone()));
    }
    if meta.rating.is_some() {
        row.rating = meta.rating;
    }
    if meta.runtime_minutes.is_some() {
        row.runtime_minutes = meta.runtime_minutes.map(|m| m as i16);
    }
    row.updated_at = now;
}

/// Source track as an analysis track (instead of ffprobe).
fn stream_info(s: &MirrorStream) -> StreamInfo {
    let kind = match s.kind.as_str() {
        "video" => Some(StreamKind::Video),
        "audio" => Some(StreamKind::Audio),
        "subtitle" => Some(StreamKind::Subtitle),
        _ => Some(StreamKind::Attachment),
    };
    let codec = s.codec.to_ascii_lowercase();
    let title = s.title.clone().filter(|t| !t.trim().is_empty());
    let commentary = title.as_deref().is_some_and(|t| {
        let t = t.to_lowercase();
        t.contains("commentary") || t.contains("komentář")
    });
    let chroma = s.pixel_format.as_deref().and_then(|p| {
        ["420", "422", "444"]
            .iter()
            .find(|c| p.contains(*c))
            .map(|c| format!("{}:{}:{}", &c[0..1], &c[1..2], &c[2..3]))
    });
    StreamInfo {
        stream_index: s.index,
        kind,
        is_text: (kind == Some(StreamKind::Subtitle)).then(|| {
            ["subrip", "srt", "ass", "ssa", "webvtt", "mov_text", "text"].contains(&codec.as_str())
        }),
        is_lossless: s.lossless.or_else(|| {
            (kind == Some(StreamKind::Audio)).then(|| {
                ["truehd", "mlp", "flac", "alac"].contains(&codec.as_str())
                    || codec.starts_with("pcm_")
            })
        }),
        level: s.level.as_deref().map(|l| video_level(&codec, l)),
        codec,
        profile: s.profile.clone(),
        bitrate: s.bitrate,
        language: s.language.as_deref().and_then(lang::normalize),
        title,
        is_default: s.default,
        is_forced: s.forced,
        width: s.width,
        height: s.height,
        frame_rate: s.frame_rate,
        bit_depth: s.bit_depth,
        chroma,
        scan_type: (kind == Some(StreamKind::Video)).then(|| {
            if s.interlaced {
                "interlaced"
            } else {
                "progressive"
            }
            .to_owned()
        }),
        color_primaries: s.color_primaries.clone(),
        color_transfer: s.color_transfer.clone(),
        color_matrix: s.color_matrix.clone(),
        hdr_formats: s.hdr.iter().filter_map(|h| HdrFormat::parse(h)).collect(),
        dv_profile: s.dv_profile,
        dv_level: s.dv_level,
        dv_bl_compat: s.dv_bl_compat,
        channels: s.channels,
        channel_layout: s.channel_layout.clone(),
        sample_rate: s.sample_rate,
        spatial: s.spatial.as_deref().map(Spatial::parse).unwrap_or_default(),
        is_commentary: commentary,
        is_sdh: s.sdh,
        ..StreamInfo::default()
    }
}

/// Codec level as from the analysis: a raw number from ffprobe (41, 150) → `4.1`, `5.0`.
fn video_level(codec: &str, level: &str) -> String {
    match (codec, level.trim().parse::<f64>()) {
        ("hevc", Ok(n)) if n > 10.0 => format!("{:.1}", n / 30.0),
        ("h264", Ok(n)) if n > 9.0 => format!("{:.1}", n / 10.0),
        _ => level.trim().to_owned(),
    }
}

/// File analysis from the source's data.
fn analysis_of(file: &MirrorFile) -> Analysis {
    Analysis {
        container: file.container.clone(),
        duration_ms: file.duration_ms,
        bitrate: file.bitrate,
        chapters_count: file.chapters,
        streams: file.streams.iter().map(stream_info).collect(),
        suggested_forced: Vec::new(),
        warnings: vec!["from_source".into()],
    }
}

/// Downloads item images from the source in the background (only new or changed addresses).
fn spawn_images(state: &AppState, item_id: Uuid, wanted: Vec<MirrorImage>) {
    if wanted.is_empty() || !state.settings().snapshot().bool(keys::IMAGES_AUTO_DOWNLOAD) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        let Ok(current) = items::images(state.db(), item_id).await else {
            return;
        };
        for image in wanted {
            if !matches!(
                image.kind.as_str(),
                "poster" | "backdrop" | "logo" | "still"
            ) || current
                .iter()
                .any(|c| c.kind == image.kind && c.source_url.as_deref() == Some(&image.url))
            {
                continue;
            }
            let Ok(_permit) = IMAGE_DOWNLOADS.acquire().await else {
                return;
            };
            if let Err(err) = images::download(&state, item_id, &image.kind, &image.url).await {
                tracing::debug!(%item_id, kind = image.kind, error = %err, "source image download failed");
            }
        }
    });
}

impl HostImport {
    /// Item by the source ID.
    async fn by_source(
        &self,
        origin: &str,
        kind: &str,
        source_id: &str,
    ) -> AppResult<Option<ItemRow>> {
        match external_ids::find(self.0.db(), kind, origin, source_id).await? {
            Some(id) => Ok(items::get(self.0.db(), id).await?),
            None => Ok(None),
        }
    }

    /// Saves the item from the source: texts, source ID, without TMDB translations.
    async fn store(
        &self,
        origin: &str,
        row: &mut ItemRow,
        meta: &MirrorMeta,
        created: bool,
        now: OffsetDateTime,
    ) -> AppResult<()> {
        let db = self.0.db();
        let hash = meta_hash(
            meta,
            &format!(
                "{:?}{:?}{:?}{}",
                row.season_number, row.episode_number, row.episode_number_end, row.metadata_locked
            ),
        );
        if !created && STORED.lock().expect("stored").get(&row.id) == Some(&hash) {
            return Ok(());
        }
        apply_meta(row, meta, now);
        if created {
            items::insert(db, row).await?;
        } else {
            items::update(db, row).await?;
        }
        external_ids::set(db, row.id, origin, &meta.source_id, now).await?;
        translations::delete_for_item(db, row.id).await?;
        if row.kind == "episode" {
            items::set_air_date(db, row.id, library::air_date(meta.air_date.as_deref())).await?;
        }
        spawn_images(&self.0, row.id, meta.images.clone());
        if created {
            self.0
                .events()
                .publish(None, EventPayload::ItemAdded { item_id: row.id });
        }
        let mut stored = STORED.lock().expect("stored");
        if stored.len() >= STORED_MAX {
            stored.clear();
        }
        stored.insert(row.id, hash);
        Ok(())
    }

    /// Movie or series: by the source ID, then a title with the same TMDB/IMDb ID, otherwise new.
    async fn mirror_title(
        &self,
        origin: &str,
        req: &MirrorRequest,
        now: OffsetDateTime,
    ) -> AppResult<(ItemRow, bool)> {
        let db = self.0.db();
        let t = &req.title;
        let kind = kind_str(t.kind);
        let tmdb = t
            .external_ids
            .get("tmdb")
            .and_then(|v| v.trim().parse::<i32>().ok());
        let imdb = t
            .external_ids
            .get("imdb")
            .map(|v| v.trim().to_owned())
            .filter(|v| v.starts_with("tt"));
        let mut found = self.by_source(origin, kind, &t.meta.source_id).await?;
        if found.is_none()
            && let Some(id) = tmdb
        {
            found = items::find_by_tmdb(db, kind, id).await?;
        }
        if found.is_none()
            && let Some(id) = &imdb
        {
            found = items::find_by_imdb(db, kind, id).await?;
        }
        // title created from another metadata source (ID in the external IDs table)
        for (provider, id) in &t.external_ids {
            if found.is_some() {
                break;
            }
            let provider = provider.to_ascii_lowercase();
            if !matches!(provider.as_str(), "tmdb" | "imdb")
                && provider != origin
                && !id.trim().is_empty()
            {
                found = items::find_by_external(db, kind, &provider, id.trim()).await?;
            }
        }
        let created = found.is_none();
        let mut row = found.unwrap_or_else(|| new_item(t.kind, None, &t.meta.title, now));
        if created || row.tmdb_id.is_none() {
            row.tmdb_id = tmdb;
        }
        if created || row.imdb_id.is_none() {
            row.imdb_id = imdb;
        }
        // source chosen in Kinovna (ČSFD, TMDB…): the title metadata stays from it, the sync
        // fills in only files and missing items
        let own_source = !created
            && items::metadata_source(db, row.id)
                .await?
                .is_some_and(|s| s != origin);
        if own_source {
            // only filled-in TMDB/IMDb IDs
            items::update(db, &row).await?;
            external_ids::set(db, row.id, origin, &t.meta.source_id, now).await?;
        } else {
            self.store(origin, &mut row, &t.meta, created, now).await?;
            items::set_metadata_source(db, row.id, Some(origin)).await?;
        }
        for (provider, id) in &t.external_ids {
            let provider = provider.to_ascii_lowercase();
            if !matches!(provider.as_str(), "tmdb" | "imdb")
                && provider != origin
                && !id.trim().is_empty()
                && provider.len() <= 32
            {
                external_ids::set(db, row.id, &provider, id.trim(), now).await?;
            }
        }
        Ok((row, own_source))
    }

    /// Season (`number` = `None`) or episode under a parent by the number in the source. `keep_meta`
    /// = the title has its own metadata source: existing items are not changed, missing ones are created.
    #[allow(clippy::too_many_arguments)]
    async fn mirror_child(
        &self,
        origin: &str,
        parent: &ItemRow,
        season: u16,
        number: Option<(u16, Option<u16>)>,
        meta: &MirrorMeta,
        keep_meta: bool,
        now: OffsetDateTime,
    ) -> AppResult<ItemRow> {
        let children = items::children(self.0.db(), parent.id).await?;
        let found = children.into_iter().find(|c| match number {
            None => c.kind == "season" && c.season_number == Some(season as i16),
            Some((n, _)) => c.kind == "episode" && c.episode_number == Some(n as i16),
        });
        let created = found.is_none();
        let kind = if number.is_some() {
            ItemKind::Episode
        } else {
            ItemKind::Season
        };
        let mut row = found.unwrap_or_else(|| new_item(kind, Some(parent.id), &meta.title, now));
        row.season_number = Some(season as i16);
        if let Some((n, end)) = number {
            row.episode_number = Some(n as i16);
            row.episode_number_end = end.filter(|e| *e > n).map(|e| e as i16);
        }
        // title with its own metadata source: existing seasons and episodes stay as they are
        if created || !keep_meta {
            self.store(origin, &mut row, meta, created, now).await?;
        }
        // order within the season by number (the episode name sorts wrongly)
        let order = number.map_or(season, |(n, _)| n);
        if row.sort_title.as_deref() != Some(&format!("{order:04}")) {
            row.sort_title = Some(format!("{order:04}"));
            items::update(self.0.db(), &row).await?;
        }
        Ok(row)
    }

    /// New file with data from the source (without analysis), with subtitles and audio next to it.
    async fn insert_file(
        &self,
        root: &roots::RootRow,
        rel_path: &str,
        target: &ItemRow,
        file: &MirrorFile,
        origin: &str,
        now: OffsetDateTime,
    ) -> AppResult<Uuid> {
        let state = &self.0;
        let analysis = analysis_of(file);
        let summary = summarize(&analysis.streams, analysis.chapters_count);
        let file_id = Uuid::now_v7();
        let inputs: Vec<ExternalInput> = find_external(root, rel_path)
            .into_iter()
            .map(|t| ExternalInput::Local {
                root_id: t.root_id,
                rel_path: t.rel_path,
                language: t.language,
                forced: t.is_forced,
                title: None,
            })
            .collect();
        let external = prepare_external(state, file_id, &inputs).await?;
        let mut tx = state.db().begin().await?;
        pending::delete_path(&mut *tx, root.id, rel_path).await?;
        db_media::insert_file(
            &mut tx,
            &NewFile {
                id: file_id,
                added_at: file.added_at.map(|at| at.min(now)),
                media_item_id: target.id,
                source_kind: sources::LOCAL.into(),
                root_id: Some(root.id),
                rel_path: Some(rel_path.to_owned()),
                url: None,
                http_headers: None,
                delivery_mode: "proxy".into(),
                supports_range: true,
                source_config: None,
                etag: None,
                transform_id: None,
                transform_config: None,
                transform_rule_id: None,
                label: suggest_label(&summary),
                size: file.size.map(|s| s as i64),
                plain_size: None,
                mtime: None,
                quick_hash: None,
                container: analysis.container.clone(),
                duration_ms: analysis.duration_ms,
                bitrate: analysis.bitrate,
                probe: json!({ "source": origin }),
                mediainfo: None,
                summary: analysis::summary_row(&summary),
                now,
            },
        )
        .await?;
        let rows = analysis::stream_rows(file_id, &analysis);
        db_media::replace_streams(&mut tx, file_id, &rows).await?;
        for track in &external {
            db_files::insert_external_track(&mut *tx, track).await?;
        }
        tx.commit().await?;
        state.events().publish(
            None,
            EventPayload::FileAdded {
                item_id: target.id,
                file_id,
            },
        );
        Ok(file_id)
    }

    /// Result for a library file: its item and the movie or series it belongs to.
    async fn outcome_of_file(
        &self,
        file_id: Uuid,
        status: MirrorStatus,
    ) -> AppResult<Option<MirrorOutcome>> {
        let state = &self.0;
        let Some(file) = db_files::file(state.db(), file_id).await? else {
            return Ok(None);
        };
        let Some(item) = items::get(state.db(), file.media_item_id).await? else {
            return Ok(None);
        };
        let title_id = match crate::services::library_host::HostLibrary(state.clone())
            .series_of(&item)
            .await
            .map_err(|e| AppError::Unavailable(e.to_string()))?
        {
            Some(series) => series.id,
            None => item.id,
        };
        Ok(Some(MirrorOutcome {
            status,
            title_id,
            season_id: None,
            item_id: item.id,
            file_id,
        }))
    }

    /// A title the source did not recognize: the earlier bare title from the copy is removed, the file goes by the scan
    /// rules (another version of a title in the folder, an unambiguous match on TMDB), otherwise to Found.
    async fn unidentified(
        &self,
        origin: &str,
        req: &MirrorRequest,
        root: &roots::RootRow,
        rel_path: &str,
    ) -> AppResult<MirrorOutcome> {
        let state = &self.0;
        let kind = kind_str(req.title.kind);
        if let Some(bare) = self
            .by_source(origin, kind, &req.title.meta.source_id)
            .await?
            && bare.tmdb_id.is_none()
            && bare.imdb_id.is_none()
        {
            items::delete(state.db(), bare.id).await?;
            tracing::info!(plugin = origin, title = %bare.title, "unidentified title from the source removed");
        }
        // the file is already in the library (e.g. as another version of a recognized title): it does not
        // belong in Found, it stays where it is
        if let Some(file_id) = db_files::find_local(state.db(), root.id, rel_path).await? {
            if let Some(outcome) = self.outcome_of_file(file_id, MirrorStatus::Updated).await? {
                return Ok(outcome);
            }
        } else if !pending::exists(state.db(), root.id, rel_path).await? {
            let mut auto = AutoImport::default();
            if let Ok(Handled::Imported) = handle_found(
                state,
                root,
                rel_path,
                req.file.size.unwrap_or(0),
                &mut Suggestions::default(),
                &mut auto,
            )
            .await
                && let Some(file_id) = db_files::find_local(state.db(), root.id, rel_path).await?
                && let Some(outcome) = self.outcome_of_file(file_id, MirrorStatus::Added).await?
            {
                return Ok(outcome);
            }
        }
        Err(AppError::BadRequest(
            "not identified in Jellyfin (no TMDB, IMDb or TVDB ID) and not clear: waits in Found files".into(),
        ))
    }

    async fn run_mirror(&self, origin: &str, req: MirrorRequest) -> AppResult<MirrorOutcome> {
        let state = &self.0;
        let now = OffsetDateTime::now_utc();
        if !matches!(req.title.kind, ItemKind::Movie | ItemKind::Series) {
            return Err(AppError::field("kind", "allowed values: movie, series"));
        }
        if req.title.meta.source_id.trim().is_empty() {
            return Err(AppError::field(
                "source_id",
                "the item ID at the source is required",
            ));
        }
        let rel_path = split_rel_path(&req.file.rel_path)
            .map_err(|e| AppError::field("rel_path", e.to_string()))?
            .join("/");
        let root = roots::get(state.db(), req.file.root_id)
            .await?
            .filter(|r| r.active)
            .ok_or_else(|| {
                AppError::field("root_id", "storage root does not exist or is inactive")
            })?;
        if kinovna_domain::paths::resolve_in_root(Path::new(&root.mount_path), &rel_path).is_err() {
            return Err(AppError::field(
                "rel_path",
                "the file is not in the storage root",
            ));
        }

        if !identified(state, &req.title) {
            return self.unidentified(origin, &req, &root, &rel_path).await;
        }
        let (title, keep_meta) = self.mirror_title(origin, &req, now).await?;
        let (season_id, target) = match (req.title.kind, &req.season, &req.episode) {
            (ItemKind::Movie, _, _) => (None, title.clone()),
            (_, Some(season), Some(episode)) => {
                let s = self
                    .mirror_child(
                        origin,
                        &title,
                        season.number,
                        None,
                        &season.meta,
                        keep_meta,
                        now,
                    )
                    .await?;
                let e = self
                    .mirror_child(
                        origin,
                        &s,
                        season.number,
                        Some((episode.number, episode.number_end)),
                        &episode.meta,
                        keep_meta,
                        now,
                    )
                    .await?;
                (Some(s.id), e)
            }
            _ => {
                return Err(AppError::field(
                    "episode",
                    "season and episode are required",
                ));
            }
        };

        let (status, file_id) = match db_files::find_local(state.db(), root.id, &rel_path).await? {
            Some(file_id) => {
                // the file is already in the library: it belongs where the source puts it
                let file = db_files::file(state.db(), file_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                let moved = file.media_item_id != target.id;
                if moved {
                    db_files::set_item(state.db(), file_id, target.id).await?;
                    tracing::info!(plugin = origin, path = %rel_path, "file moved to the item from the source");
                }
                // added date from the source (previously taken-over files have the takeover time)
                let dated = match req.file.added_at {
                    Some(at) => db_files::set_added_at(state.db(), file_id, at.min(now)).await?,
                    None => false,
                };
                if moved || dated {
                    let mut conn = state.db().acquire().await?;
                    items::refresh_content_added(&mut conn, target.id).await?;
                    if moved {
                        items::refresh_content_added(&mut conn, file.media_item_id).await?;
                    }
                }
                (MirrorStatus::Updated, file_id)
            }
            None => {
                let id = self
                    .insert_file(&root, &rel_path, &target, &req.file, origin, now)
                    .await?;
                (MirrorStatus::Added, id)
            }
        };
        Ok(MirrorOutcome {
            status,
            title_id: title.id,
            season_id,
            item_id: target.id,
            file_id,
        })
    }
}

#[async_trait]
impl LibraryMirror for HostImport {
    /// A concurrent takeover of different titles occasionally deadlocks in the database: retry.
    async fn mirror(&self, origin: &str, request: MirrorRequest) -> ExtResult<MirrorOutcome> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.run_mirror(origin, request.clone()).await {
                Err(err) if attempt < DEADLOCK_RETRIES && is_deadlock(&err) => {
                    tokio::time::sleep(std::time::Duration::from_millis(200 * attempt as u64))
                        .await;
                }
                result => return result.map_err(AppError::into_ext),
            }
        }
    }

    async fn finish_title(&self, origin: &str, title_id: Uuid) -> ExtResult<u32> {
        let db = self.0.db();
        let ids = items::orphans_of_source(db, title_id, origin)
            .await
            .map_err(|e| AppError::from(e).into_ext())?;
        let mut removed = 0;
        for id in &ids {
            if items::delete(db, *id)
                .await
                .map_err(|e| AppError::from(e).into_ext())?
            {
                removed += 1;
            }
        }
        if removed > 0 {
            tracing::info!(plugin = origin, %title_id, removed, "items not in the source removed");
            self.0
                .events()
                .publish(None, EventPayload::ItemUpdated { item_id: title_id });
        }
        Ok(removed)
    }
}
