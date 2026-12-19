//! Library reading for clients: listing, detail with versions and tracks, descendants, images.

use std::collections::HashMap;

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use kinovna_db::files::{self as db_files, ExternalTrackRow, FileRow};
use kinovna_db::items::{self, ImageRow, ItemRow, ListFilter};
use kinovna_db::media::{StreamRow, Summary};
use kinovna_db::translations;
use kinovna_db::visibility;
use kinovna_domain::permissions::LIBRARY_STAFF;
use kinovna_domain::signing::{self, Signature};
use kinovna_media::analysis::summary::{FileSummary, badges};
use kinovna_media::analysis::{HdrFormat, lang};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{AppError, AppResult, Problem};
use crate::routes::people::{self, CastDto, CrewDto};
use crate::services::external_ids::{self, ExternalIdDto};
use crate::services::watch::{self, UserDataDto};
use crate::services::{external, i18n, images, profiles};
use crate::state::AppState;

pub const TAG: &str = "library";

#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct ImagesDto {
    /// Signed relative URLs (`?w=` for a WebP thumbnail).
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub logo: Option<String>,
    pub still: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StreamDto {
    pub id: Uuid,
    pub index: i32,
    /// `video`, `audio`, `subtitle`, `attachment`
    pub kind: String,
    pub codec: String,
    pub codec_commercial: Option<String>,
    pub profile: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_sdh: bool,
    pub is_commentary: bool,
    pub is_text: Option<bool>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub frame_rate: Option<f64>,
    pub bit_depth: Option<i16>,
    pub hdr_formats: Vec<String>,
    pub dv_profile: Option<i16>,
    pub channels: Option<i16>,
    pub channel_layout: Option<String>,
    /// `none`, `atmos`, `dtsx`, `auro3d`
    pub spatial: String,
    pub is_lossless: Option<bool>,
    pub bitrate: Option<i64>,
    /// Fields edited manually (re-analysis does not overwrite them).
    pub overridden: Vec<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExternalTrackDto {
    pub id: Uuid,
    /// `subtitle` or `audio`
    pub kind: String,
    /// `library`, `http`, `generated`, `provider`, `upload`
    pub source: String,
    /// Extension the subtitles come from (`source = provider`).
    pub provider: Option<String>,
    /// Audio sidecar: source track (`stream_index`).
    pub derived_from_stream: Option<i32>,
    pub codec: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_forced: bool,
    /// Text subtitles (not pictures like PGS or VobSub); `false` for audio.
    pub is_text: bool,
}

/// Where the version comes from (administrator only). Headers are never returned.
#[derive(Debug, Serialize, ToSchema)]
pub struct SourceDto {
    pub kind: String,
    pub root_id: Option<Uuid>,
    /// Storage name (`media`).
    pub root_name: Option<String>,
    pub rel_path: Option<String>,
    /// Full path on the server (`/data/media/Movies/…`).
    pub full_path: Option<String>,
    pub url: Option<String>,
    pub has_headers: bool,
    pub delivery_mode: String,
    pub transform_id: Option<String>,
    pub transform_rule_id: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct VersionDto {
    pub id: Uuid,
    pub label: Option<String>,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    /// Size of the data the client receives (after the transform).
    pub size: Option<i64>,
    pub bitrate: Option<i64>,
    /// `ok`, `missing`, `unreachable`
    pub status: String,
    /// Source outside the server's storage (link to a website, plugin), not a file from its own disks.
    pub remote: bool,
    pub resolution_class: Option<String>,
    pub hdr_formats: Vec<String>,
    pub best_audio: Option<String>,
    pub audio_languages: Vec<String>,
    pub subtitle_languages: Vec<String>,
    /// E.g. `["4K", "DV P8", "HDR10+", "TrueHD Atmos 7.1", "CZ · EN audio"]`.
    pub badges: Vec<String>,
    pub streams: Vec<StreamDto>,
    pub external_tracks: Vec<ExternalTrackDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceDto>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub added_at: OffsetDateTime,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ItemSummaryDto {
    pub id: Uuid,
    /// `movie`, `series`, `season`, `episode`
    pub kind: String,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i16>,
    /// Description in the user's language (the card on the home screen and in the library shows the beginning).
    pub overview: Option<String>,
    /// TMDB rating (0–10), `null` = unknown.
    pub rating: Option<f32>,
    pub season_number: Option<i16>,
    pub episode_number: Option<i16>,
    pub episode_number_end: Option<i16>,
    pub images: ImagesDto,
    /// Badges of the best version (for movies and episodes).
    pub badges: Vec<String>,
    pub versions: usize,
    /// Has at least one available version (for episodes: the episode is not missing).
    pub available: bool,
    /// Watch state of the signed-in user.
    pub user_data: Option<UserDataDto>,
    /// Episode and season: the series (cards in the "Continue" and "Next episode" rows).
    pub series_id: Option<Uuid>,
    pub series_title: Option<String>,
    /// Locked by the profile's parental lock: plays after entering the PIN (blur the poster).
    pub locked: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ItemDto {
    pub id: Uuid,
    pub kind: String,
    pub parent_id: Option<Uuid>,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<i16>,
    pub season_number: Option<i16>,
    pub episode_number: Option<i16>,
    pub episode_number_end: Option<i16>,
    pub overview: Option<String>,
    pub runtime_minutes: Option<i16>,
    pub genres: Vec<String>,
    pub tmdb_id: Option<i32>,
    pub imdb_id: Option<String>,
    /// Viewer's minimum age (for episodes and seasons not inherited from the series), `null` = unknown.
    pub age_rating: Option<u8>,
    /// Adult content (erotica, porn).
    pub adult: bool,
    /// Locked by the profile's parental lock: plays after entering the PIN.
    pub locked: bool,
    /// TMDB rating (0–10) and vote count.
    pub rating: Option<f32>,
    pub rating_votes: Option<u32>,
    /// All external IDs (TMDB, IMDb and other providers, e.g. from plugins) with links.
    pub external_ids: Vec<ExternalIdDto>,
    /// Metadata source the title is refreshed from (`tmdb`, `csfd`, `imdb`…, for a copy from another
    /// server its plugin, e.g. `jellyfin`); movies and series only.
    pub metadata_source: Option<String>,
    pub metadata_locked: bool,
    pub images: ImagesDto,
    pub versions: Vec<VersionDto>,
    /// Texts by language (administrator only, for editing).
    pub translations: Vec<TranslationDto>,
    /// Watch state of the signed-in user.
    pub user_data: Option<UserDataDto>,
    /// Episode: the next episode of the series (play next).
    pub next_item_id: Option<Uuid>,
    /// Episode and season: the series they belong to (link in the detail).
    pub series_id: Option<Uuid>,
    pub series_title: Option<String>,
    /// Version the user chose (for an episode by the choice for the series), `null` = automatic.
    pub preferred_version_id: Option<Uuid>,
    /// Actors (most important roles first); for a season and episode from the series.
    pub cast: Vec<CastDto>,
    /// Creators (direction, writing, music…); for a season and episode from the series.
    pub crew: Vec<CrewDto>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TranslationDto {
    /// `en`, `cs`, `sk`
    pub language: String,
    pub title: Option<String>,
    pub overview: Option<String>,
    pub genres: Vec<String>,
}

pub fn hdr_list(set: &Option<String>) -> Vec<String> {
    set.as_deref()
        .map(|s| {
            s.split(',')
                .filter(|x| !x.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Summary from the DB for badge computation.
/// Badges of an item in a listing: technical info from the first version, audio and subtitle languages from all versions
/// (dubbing tends to be in a later added version, the first may have only subtitles).
fn item_badges(files: &[&FileRow]) -> Vec<String> {
    let Some((first, rest)) = files.split_first() else {
        return Vec::new();
    };
    let mut summary = file_summary(&first.summary);
    for f in rest {
        let other = file_summary(&f.summary);
        for (list, more) in [
            (&mut summary.audio_languages, other.audio_languages),
            (&mut summary.subtitle_languages, other.subtitle_languages),
        ] {
            for l in more {
                if !list.contains(&l) {
                    list.push(l);
                }
            }
        }
    }
    badges(&summary)
}

pub fn file_summary(s: &Summary) -> FileSummary {
    FileSummary {
        resolution_class: s.resolution_class.clone(),
        video_codec: s.video_codec.clone(),
        hdr_formats: hdr_list(&s.hdr_formats)
            .iter()
            .filter_map(|h| HdrFormat::parse(h))
            .collect(),
        dv_profile: s.dv_profile,
        best_audio: s.best_audio.clone(),
        has_atmos: s.has_atmos,
        has_dtsx: s.has_dtsx,
        has_lossless_audio: s.has_lossless_audio,
        audio_languages: s.audio_languages.0.clone(),
        subtitle_languages: s.subtitle_languages.0.clone(),
        chapters_count: s.chapters_count,
    }
}

/// Track fields that can be edited manually (`PATCH /admin/streams/{id}`).
pub const OVERRIDABLE: &[&str] = &["language", "title", "is_forced", "is_sdh", "is_default"];

/// Applies manual edits to a track from the analysis.
pub fn apply_overrides(
    mut s: StreamRow,
    overrides: &[(String, Value)],
) -> (StreamRow, Vec<String>) {
    let mut fields = Vec::new();
    for (field, value) in overrides {
        let applied = match field.as_str() {
            "language" => {
                s.language = value.as_str().and_then(lang::normalize);
                true
            }
            "title" => {
                s.title = value.as_str().map(str::to_owned).filter(|t| !t.is_empty());
                true
            }
            "is_forced" => value.as_bool().map(|v| s.is_forced = v).is_some(),
            "is_sdh" => value.as_bool().map(|v| s.is_sdh = v).is_some(),
            "is_default" => value.as_bool().map(|v| s.is_default = v).is_some(),
            _ => false,
        };
        if applied {
            fields.push(field.clone());
        }
    }
    (s, fields)
}

fn stream_dto(s: StreamRow, overridden: Vec<String>) -> StreamDto {
    StreamDto {
        id: s.id,
        index: s.stream_index,
        kind: s.kind,
        codec: s.codec,
        codec_commercial: s.codec_commercial,
        profile: s.profile,
        language: s.language,
        title: s.title,
        is_default: s.is_default,
        is_forced: s.is_forced,
        is_sdh: s.is_sdh,
        is_commentary: s.is_commentary,
        is_text: s.is_text,
        width: s.width,
        height: s.height,
        frame_rate: s.frame_rate,
        bit_depth: s.bit_depth,
        hdr_formats: hdr_list(&s.hdr_formats),
        dv_profile: s.dv_profile,
        channels: s.channels,
        channel_layout: s.channel_layout,
        spatial: s.spatial,
        is_lossless: s.is_lossless,
        bitrate: s.bitrate,
        overridden,
    }
}

/// Loaded versions with their tracks and external tracks.
pub struct Versions {
    pub files: Vec<FileRow>,
    /// Storages: ID → (name, folder on the server).
    roots: HashMap<Uuid, (String, String)>,
    streams: HashMap<Uuid, Vec<StreamRow>>,
    external: HashMap<Uuid, Vec<ExternalTrackRow>>,
    overrides: HashMap<Uuid, Vec<(String, Value)>>,
}

impl Versions {
    pub async fn load(state: &AppState, item_ids: &[Uuid]) -> AppResult<Self> {
        let files = db_files::files_of_items(state.db(), item_ids).await?;
        Ok(Self::with_files(state, files).await?)
    }

    /// Only tracks of the given files (without loading the file rows).
    pub async fn load_files(state: &AppState, file_ids: &[Uuid]) -> sqlx::Result<Self> {
        let mut v = Self::with_files(state, Vec::new()).await?;
        for s in db_files::streams_of_files(state.db(), file_ids).await? {
            v.streams.entry(s.media_file_id).or_default().push(s);
        }
        for (stream_id, field, value) in db_files::overrides(state.db(), file_ids).await? {
            v.overrides
                .entry(stream_id)
                .or_default()
                .push((field, value.0));
        }
        Ok(v)
    }

    async fn with_files(state: &AppState, files: Vec<FileRow>) -> sqlx::Result<Self> {
        let ids: Vec<Uuid> = files.iter().map(|f| f.id).collect();
        let mut streams: HashMap<Uuid, Vec<StreamRow>> = HashMap::new();
        for s in db_files::streams_of_files(state.db(), &ids).await? {
            streams.entry(s.media_file_id).or_default().push(s);
        }
        let mut external: HashMap<Uuid, Vec<ExternalTrackRow>> = HashMap::new();
        for t in db_files::external_tracks(state.db(), &ids).await? {
            external.entry(t.media_file_id).or_default().push(t);
        }
        let mut overrides: HashMap<Uuid, Vec<(String, Value)>> = HashMap::new();
        for (stream_id, field, value) in db_files::overrides(state.db(), &ids).await? {
            overrides
                .entry(stream_id)
                .or_default()
                .push((field, value.0));
        }
        let roots = kinovna_db::roots::list(state.db())
            .await?
            .into_iter()
            .map(|r| (r.id, (r.name, r.mount_path)))
            .collect();
        Ok(Self {
            files,
            roots,
            streams,
            external,
            overrides,
        })
    }

    /// Tracks of a file with manual edits applied.
    pub fn streams(&self, file_id: Uuid) -> Vec<(StreamRow, Vec<String>)> {
        self.streams
            .get(&file_id)
            .map(|list| {
                list.iter()
                    .map(|s| {
                        apply_overrides(
                            s.clone(),
                            self.overrides.get(&s.id).map_or(&[][..], |o| o.as_slice()),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// External tracks of a file (subtitles, generated audio).
    pub fn external(&self, file_id: Uuid) -> &[ExternalTrackRow] {
        self.external.get(&file_id).map_or(&[], Vec::as_slice)
    }

    pub fn of_item(&self, item_id: Uuid) -> impl Iterator<Item = &FileRow> {
        self.files
            .iter()
            .filter(move |f| f.media_item_id == item_id)
    }

    pub fn version(&self, f: &FileRow, admin: bool) -> VersionDto {
        VersionDto {
            id: f.id,
            label: f.label.clone(),
            container: f.container.clone(),
            duration_ms: f.duration_ms,
            size: f.plain_size.or(f.size),
            bitrate: f.bitrate,
            status: f.status.clone(),
            remote: f.source_kind != "local",
            resolution_class: f.summary.resolution_class.clone(),
            hdr_formats: hdr_list(&f.summary.hdr_formats),
            best_audio: f.summary.best_audio.clone(),
            audio_languages: f.summary.audio_languages.0.clone(),
            subtitle_languages: f.summary.subtitle_languages.0.clone(),
            badges: badges(&file_summary(&f.summary)),
            streams: self
                .streams(f.id)
                .into_iter()
                .map(|(s, o)| stream_dto(s, o))
                .collect(),
            external_tracks: self
                .external
                .get(&f.id)
                .map(|list| {
                    list.iter()
                        .map(|t| ExternalTrackDto {
                            id: t.id,
                            kind: t.kind.clone(),
                            source: t.source.clone(),
                            provider: t.provider.clone(),
                            derived_from_stream: t.derived_from_stream,
                            codec: t.codec.clone(),
                            language: t.language.clone(),
                            title: t.title.clone(),
                            is_forced: t.is_forced,
                            is_text: t.kind == "subtitle"
                                && crate::services::subtitles::is_text_codec(&t.codec),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            source: admin.then(|| {
                let root = f.root_id.and_then(|id| self.roots.get(&id));
                SourceDto {
                    kind: f.source_kind.clone(),
                    root_id: f.root_id,
                    root_name: root.map(|(name, _)| name.clone()),
                    full_path: root
                        .zip(f.rel_path.as_deref())
                        .map(|((_, mount), rel)| crate::services::sources::full_path(mount, rel)),
                    rel_path: f.rel_path.clone(),
                    url: f.url.clone(),
                    has_headers: f.http_headers.is_some(),
                    delivery_mode: f.delivery_mode.clone(),
                    transform_id: f.transform_id.clone(),
                    transform_rule_id: f.transform_rule_id,
                }
            }),
            added_at: f.added_at,
        }
    }
}

fn images_dto(state: &AppState, rows: &[&ImageRow], user_id: Uuid) -> ImagesDto {
    let url = |kind: &str| {
        rows.iter()
            .find(|i| i.kind == kind)
            .map(|i| images::signed_url(state, i.id, user_id))
    };
    ImagesDto {
        poster: url("poster"),
        backdrop: url("backdrop"),
        logo: url("logo"),
        still: url("still"),
    }
}

/// Main images that an episode and season inherit: first the season's (for an episode), then the series'.
async fn inherited_images(
    state: &AppState,
    item: &ItemRow,
    series_id: Option<Uuid>,
) -> AppResult<Vec<ImageRow>> {
    let mut owners = Vec::new();
    if item.kind == "episode"
        && let Some(season) = item.parent_id
        && Some(season) != series_id
    {
        owners.push(season);
    }
    if matches!(item.kind.as_str(), "episode" | "season") {
        owners.extend(series_id);
    }
    let mut out = Vec::new();
    for owner in owners {
        out.extend(
            items::images(state.db(), owner)
                .await?
                .into_iter()
                .filter(|i| i.is_primary),
        );
    }
    Ok(out)
}

/// Series of episodes and seasons (localized name) by item ID.
async fn series_of(
    state: &AppState,
    rows: &[ItemRow],
    lang: &str,
) -> AppResult<HashMap<Uuid, ItemRow>> {
    let parents: Vec<Uuid> = rows
        .iter()
        .filter(|r| matches!(r.kind.as_str(), "episode" | "season"))
        .filter_map(|r| r.parent_id)
        .collect();
    let seasons: HashMap<Uuid, ItemRow> = items::get_many(state.db(), &parents)
        .await?
        .into_iter()
        .map(|r| (r.id, r))
        .collect();
    // episode → season → series, season → series
    let series_id = |r: &ItemRow| -> Option<Uuid> {
        match r.kind.as_str() {
            "season" => r.parent_id,
            "episode" => r
                .parent_id
                .and_then(|p| seasons.get(&p))
                .and_then(|s| s.parent_id),
            _ => None,
        }
    };
    let ids: Vec<Uuid> = rows.iter().filter_map(series_id).collect();
    let mut series = items::get_many(state.db(), &ids).await?;
    i18n::localize(state, &mut series, lang).await?;
    let by_id: HashMap<Uuid, ItemRow> = series.into_iter().map(|s| (s.id, s)).collect();
    Ok(rows
        .iter()
        .filter_map(|r| {
            series_id(r)
                .and_then(|id| by_id.get(&id))
                .map(|s| (r.id, s.clone()))
        })
        .collect())
}

/// Item summary records (listing, descendants).
pub async fn summaries(
    state: &AppState,
    mut rows: Vec<ItemRow>,
    user_id: Uuid,
) -> AppResult<Vec<ItemSummaryDto>> {
    let lang = i18n::user_language(state, user_id).await?;
    i18n::localize(state, &mut rows, &lang).await?;
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let images = items::primary_images(state.db(), &ids).await?;
    let versions = Versions::load(state, &ids).await?;
    let mut user_data = watch::user_data(state, user_id, &rows).await?;
    let series = series_of(state, &rows, &lang).await?;
    let locked = profiles::locked(state, user_id, &ids).await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let item_images: Vec<&ImageRow> =
                images.iter().filter(|i| i.media_item_id == r.id).collect();
            let files: Vec<&FileRow> = versions.of_item(r.id).collect();
            ItemSummaryDto {
                user_data: user_data.remove(&r.id),
                series_id: series.get(&r.id).map(|s| s.id),
                series_title: series.get(&r.id).map(|s| s.title.clone()),
                locked: locked.contains(&r.id),
                badges: item_badges(&files),
                versions: files.len(),
                available: files.iter().any(|f| f.status == "ok")
                    || matches!(r.kind.as_str(), "series" | "season"),
                images: images_dto(state, &item_images, user_id),
                id: r.id,
                kind: r.kind,
                title: r.title,
                original_title: r.original_title,
                year: r.year,
                overview: r.overview,
                rating: r.rating,
                season_number: r.season_number,
                episode_number: r.episode_number,
                episode_number_end: r.episode_number_end,
            }
        })
        .collect())
}

/// Item detail. An administrator also sees the origin of versions (paths, URLs, transforms).
pub async fn item_dto(
    state: &AppState,
    item: ItemRow,
    user_id: Uuid,
    admin: bool,
) -> AppResult<ItemDto> {
    let ids = external_ids::of_items(state, std::slice::from_ref(&item)).await?;
    let metadata_source = if matches!(item.kind.as_str(), "movie" | "series") {
        Some(
            kinovna_db::items::metadata_source(state.db(), item.id)
                .await?
                .unwrap_or_else(|| crate::services::library::TMDB.to_owned()),
        )
    } else {
        None
    };
    let external = external_ids::dtos(state, &item, ids.get(&item.id).map_or(&[], Vec::as_slice));
    // admin edits texts by language
    let translations = if admin {
        translations::of_item(state.db(), item.id)
            .await?
            .into_iter()
            .map(|t| TranslationDto {
                language: t.language,
                title: t.title,
                overview: t.overview,
                genres: t.genres.map(|g| g.0).unwrap_or_default(),
            })
            .collect()
    } else {
        Vec::new()
    };
    let lang = i18n::user_language(state, user_id).await?;
    let mut localized = [item];
    i18n::localize(state, &mut localized, &lang).await?;
    let [item] = localized;
    let series = series_of(state, std::slice::from_ref(&item), &lang)
        .await?
        .remove(&item.id);
    let images = items::images(state.db(), item.id).await?;
    let mut image_refs: Vec<&ImageRow> = images.iter().filter(|i| i.is_primary).collect();
    // An episode and season without their own cover / background take the images of the season and series
    // (otherwise an episode detail would stay without a cover when both the season and series have one).
    let inherited = inherited_images(state, &item, series.as_ref().map(|s| s.id)).await?;
    for kind in ["poster", "backdrop", "logo"] {
        let has = |k: &str| image_refs.iter().any(|i| i.kind == k);
        // an episode's background is replaced by its scene still
        if has(kind) || (kind == "backdrop" && has("still")) {
            continue;
        }
        if let Some(img) = inherited.iter().find(|i| i.kind == kind) {
            image_refs.push(img);
        }
    }
    let versions = Versions::load(state, &[item.id]).await?;
    // the detail always has a state (favorites, lists), even if the user has not started the item yet
    let user_data = Some(
        watch::user_data(state, user_id, std::slice::from_ref(&item))
            .await?
            .remove(&item.id)
            .unwrap_or_default(),
    );
    let next_item_id = watch::next_episode(state, &item).await?;
    let preferred_version_id =
        watch::preferred_file(state, user_id, &item, &versions.files).await?;
    // cast belongs to the movie or series (a season and episode inherit it)
    let credits_of = match item.kind.as_str() {
        "season" => item.parent_id.unwrap_or(item.id),
        "episode" => watch::preference_scope(state, &item).await?,
        _ => item.id,
    };
    let (cast, crew) = people::credits(state, credits_of, user_id).await?;
    let locked = !profiles::locked(state, user_id, &[item.id])
        .await?
        .is_empty();
    Ok(ItemDto {
        images: images_dto(state, &image_refs, user_id),
        versions: versions
            .files
            .iter()
            .map(|f| versions.version(f, admin))
            .collect(),
        id: item.id,
        kind: item.kind,
        parent_id: item.parent_id,
        title: item.title,
        original_title: item.original_title,
        year: item.year,
        season_number: item.season_number,
        episode_number: item.episode_number,
        episode_number_end: item.episode_number_end,
        overview: item.overview,
        runtime_minutes: item.runtime_minutes,
        genres: item.genres.map(|g| g.0).unwrap_or_default(),
        tmdb_id: item.tmdb_id,
        age_rating: item.age_rating,
        adult: item.adult,
        locked,
        rating: item.rating,
        rating_votes: item.rating_votes,
        imdb_id: item.imdb_id,
        external_ids: external,
        metadata_source,
        metadata_locked: item.metadata_locked,
        translations,
        user_data,
        next_item_id,
        series_id: series.as_ref().map(|s| s.id),
        series_title: series.map(|s| s.title),
        preferred_version_id,
        cast,
        crew,
    })
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// `movie`, `series` (both by default)
    pub kind: Option<String>,
    /// Search in the name.
    pub q: Option<String>,
    pub genre: Option<String>,
    /// Titles with a person (actor or creator), ID from `GET /people/{id}`.
    pub person: Option<Uuid>,
    pub year: Option<i16>,
    /// `sd`, `720p`, `1080p`, `1440p`, `2160p`, `4320p`
    pub resolution: Option<String>,
    /// `hdr10`, `hdr10plus`, `hlg`, `dv`
    pub hdr: Option<String>,
    pub atmos: Option<bool>,
    /// ISO 639-2 (`cze`) or 639-1 (`cs`)
    pub audio_lang: Option<String>,
    pub subtitle_lang: Option<String>,
    /// `title` (default), `year`, `added`, `rating`
    pub sort: Option<String>,
    /// `asc` or `desc`; without it the default sort direction (name ascending, year, added
    /// and rating descending). Titles without a year or rating are always at the end.
    pub order: Option<String>,
    /// Number of items (1–200, default 50).
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ItemPage {
    pub items: Vec<ItemSummaryDto>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct GenresQuery {
    /// `movie` or `series` (both by default).
    pub kind: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct GenreDto {
    /// Genre in the user's language; value for `GET /items?genre=`.
    pub name: String,
    /// Number of movies and series with the genre (only those visible to the user's role).
    pub count: u32,
}

/// Library genres for the filter (in the user's language, by title count).
#[utoipa::path(get, path = "/genres", tag = TAG, security(("bearer" = [])), params(GenresQuery), responses((status = 200, body = Vec<GenreDto>)))]
pub async fn genres(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<GenresQuery>,
) -> AppResult<Json<Vec<GenreDto>>> {
    let lang = i18n::user_language(&state, user.user_id).await?;
    let kind = q.kind.filter(|k| matches!(k.as_str(), "movie" | "series"));
    Ok(Json(
        items::genres(state.db(), &lang, kind.as_deref(), &user.content)
            .await?
            .into_iter()
            .map(|(name, count)| GenreDto { name, count })
            .collect(),
    ))
}

/// Listing and searching movies and series.
#[utoipa::path(get, path = "/items", tag = TAG, security(("bearer" = [])), params(ListQuery), responses((status = 200, body = ItemPage)))]
pub async fn list(
    State(state): State<AppState>,
    user: AuthUser,
    Query(q): Query<ListQuery>,
) -> AppResult<Json<ItemPage>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let offset: u32 = q
        .cursor
        .as_deref()
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let filter = ListFilter {
        kind: q
            .kind
            .filter(|k| matches!(k.as_str(), "movie" | "series" | "season" | "episode")),
        q: q.q,
        genre: q.genre,
        person: q.person,
        year: q.year,
        resolution: q.resolution,
        hdr: q.hdr,
        atmos: q.atmos,
        audio_lang: q.audio_lang.as_deref().and_then(lang::normalize),
        subtitle_lang: q.subtitle_lang.as_deref().and_then(lang::normalize),
        sort: q.sort,
        descending: match q.order.as_deref() {
            None => None,
            Some("asc") => Some(false),
            Some("desc") => Some(true),
            Some(_) => return Err(AppError::field("order", "use asc or desc")),
        },
        offset,
        limit,
        visibility: (*user.content).clone(),
    };
    let rows = items::list(state.db(), &filter).await?;
    let next_cursor = (rows.len() as u32 == limit).then(|| (offset + limit).to_string());
    Ok(Json(ItemPage {
        items: summaries(&state, rows, user.user_id).await?,
        next_cursor,
    }))
}

/// Item detail including versions, tracks and badges.
#[utoipa::path(
    get,
    path = "/items/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = ItemDto), (status = 404, body = Problem))
)]
pub async fn detail(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<ItemDto>> {
    let item = items::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    require_visible(&state, &user, id).await?;
    // subtitles added next to the file show up right away
    external::sync_items(&state, &[item.id]).await;
    Ok(Json(
        item_dto(&state, item, user.user_id, user.can_any(LIBRARY_STAFF)).await?,
    ))
}

/// Seasons of a series or episodes of a season (including episodes without files, so it is visible which are missing).
#[utoipa::path(
    get,
    path = "/items/{id}/children",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<ItemSummaryDto>), (status = 404, body = Problem))
)]
pub async fn children(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<ItemSummaryDto>>> {
    items::get(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    require_visible(&state, &user, id).await?;
    let rows = visible_rows(&state, &user, items::children(state.db(), id).await?).await?;
    Ok(Json(summaries(&state, rows, user.user_id).await?))
}

/// The user's role does not see the item (content restriction) → 404, as if it did not exist.
pub async fn require_visible(state: &AppState, user: &AuthUser, id: Uuid) -> AppResult<()> {
    if visibility::is_visible(state.db(), id, &user.content).await? {
        Ok(())
    } else {
        Err(AppError::NotFound)
    }
}

/// Only items visible to the user's role (in the original order).
pub async fn visible_rows(
    state: &AppState,
    user: &AuthUser,
    rows: Vec<items::ItemRow>,
) -> AppResult<Vec<items::ItemRow>> {
    if user.content.is_all() {
        return Ok(rows);
    }
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let visible = visibility::visible_ids(state.db(), &ids, &user.content).await?;
    Ok(rows
        .into_iter()
        .filter(|r| visible.contains(&r.id))
        .collect())
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ImageQuery {
    /// Width of the WebP thumbnail (allowed values from the `images.widths` setting). Without it the original.
    pub w: Option<u32>,
    pub uid: Option<Uuid>,
    pub exp: Option<i64>,
    pub sig: Option<String>,
}

/// Item image. Authorization by a signed URL (from the item detail) or a Bearer token.
#[utoipa::path(
    get,
    path = "/images/{id}",
    tag = TAG,
    params(("id" = Uuid, Path), ImageQuery),
    responses((status = 200, description = "Image"), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn image(
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(q): Query<ImageQuery>,
    headers: HeaderMap,
    user: Option<AuthUser>,
) -> AppResult<Response> {
    let signed = match (q.uid, q.exp, q.sig) {
        (Some(uid), Some(exp), Some(sig)) => signing::verify(
            state.secrets().current().hmac_key(),
            &images::image_path(id),
            &Signature { uid, exp, sig },
            OffsetDateTime::now_utc().unix_timestamp(),
        )
        .is_ok(),
        _ => false,
    };
    if !signed && user.is_none() {
        return Err(AppError::Forbidden);
    }
    let row = items::image(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    let (path, content_type) = match q.w {
        Some(w) => {
            let w = images::allowed_width(&state, w)
                .ok_or_else(|| AppError::field("w", "width not allowed"))?;
            (images::thumbnail(&state, &row, w).await?, "image/webp")
        }
        None => {
            let ct = match row.local_path.rsplit_once('.').map(|(_, e)| e) {
                Some("png") => "image/png",
                Some("webp") => "image/webp",
                Some("svg") => "image/svg+xml",
                _ => "image/jpeg",
            };
            (state.config().data_dir.join(&row.local_path), ct)
        }
    };
    let etag = format!("\"{id}-{}\"", q.w.unwrap_or(0));
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        == Some(etag.as_str())
    {
        return Ok(StatusCode::NOT_MODIFIED.into_response());
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| AppError::NotFound)?;
    Ok((
        [
            (header::CONTENT_TYPE, content_type.to_owned()),
            (header::CACHE_CONTROL, "private, max-age=86400".to_owned()),
            (header::ETAG, etag),
        ],
        Body::from(bytes),
    )
        .into_response())
}
