//! Assigning sources to an item (server spec 5.5.2): analysis → preview → confirmation,
//! and subsequent edits of sources and tracks (5.5.3, 5.6, 5.24).

use std::collections::{BTreeMap, HashMap};
use std::path::Path as FsPath;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use futures_util::{StreamExt, stream};
use kinovna_db::files::{self as db_files, AnalysisUpdate, ExternalTrackRow, FileRow};
use kinovna_db::items::{self, ItemRow};
use kinovna_db::media::{self as db_media, NewFile};
use kinovna_db::pending;
use kinovna_db::roots::{self, RootRow};
use kinovna_domain::paths::{resolve_in_root, split_rel_path, to_rel_path};
use kinovna_domain::settings::keys;
use kinovna_extensions::events::EventPayload;
use kinovna_extensions::source::ByteRange;
use kinovna_extensions::types::ItemKind;
use kinovna_media::analysis::lang;
use kinovna_media::analysis::summary::{FileSummary, badges};
use kinovna_media::subtitles::{decode_text, guess_language};
use kinovna_media::transformed::collect;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::{Allowed, perm};
use crate::error::{AppError, AppResult, Problem};
use crate::routes::items::{OVERRIDABLE, VersionDto, Versions};
use crate::services::analysis::{self, ProbeResult};
use crate::services::library::check_target;
use crate::services::moves::{self, RelinkTarget};
use crate::services::previews::{Origin, Preview};
use crate::services::scan::walk_videos;
use crate::services::sources::{self, ManualTransform, Prepared, decrypt_config, encrypt_config};
use crate::services::{external, links, sidecar, subtitles};
use crate::state::AppState;

pub const TAG: &str = "admin-library";

/// Max. folder traversal depth (a whole season from a folder).
const MAX_DEPTH: usize = 3;
/// Max. size of external subtitles downloaded over HTTP.
const MAX_SUBTITLE_BYTES: u64 = subtitles::MAX_BYTES;
const SUBTITLE_EXTENSIONS: &[(&str, &str)] = &[
    ("srt", "subrip"),
    ("ass", "ass"),
    ("ssa", "ssa"),
    ("vtt", "webvtt"),
    ("sup", "hdmv_pgs_subtitle"),
    ("sub", "dvd_subtitle"),
];
const AUDIO_EXTENSIONS: &[(&str, &str)] = &[
    ("mka", "matroska"),
    ("ac3", "ac3"),
    ("eac3", "eac3"),
    ("dts", "dts"),
    ("aac", "aac"),
];
/// Codecs that common devices can play (without them a compatible track is suggested).
const COMPATIBLE_AUDIO: &[&str] = &["eac3", "ac3", "aac", "mp3", "mp2", "opus", "vorbis"];

// ---------- inputs ----------

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct TransformInput {
    pub transform_id: String,
    /// Key and parameters; or `rule_id` for configuration from a rule.
    #[schema(value_type = Option<HashMap<String, serde_json::Value>>)]
    pub config: Option<Value>,
    pub rule_id: Option<Uuid>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SourceInput {
    /// File or folder in a storage root (folder recursively, max. depth 3).
    Local {
        root_id: Uuid,
        rel_path: String,
        transform: Option<TransformInput>,
    },
    /// File from an extension service (`source`, the plugin's source ID): `input` = `{ "link", "password" }`.
    /// The link in the service is stored; the direct link is created by the extension on playback with the viewer's account.
    Link {
        source: String,
        #[schema(value_type = HashMap<String, serde_json::Value>)]
        input: Value,
        /// `redirect` (default: the player downloads) or `proxy`
        delivery_mode: Option<String>,
        transform: Option<TransformInput>,
    },
    /// Direct HTTP(S) link, optionally with headers (stored encrypted).
    Http {
        url: String,
        #[serde(default)]
        headers: BTreeMap<String, String>,
        /// `proxy` (default) or `redirect`
        delivery_mode: Option<String>,
        transform: Option<TransformInput>,
    },
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AnalyzeRequest {
    pub sources: Vec<SourceInput>,
}

// ---------- preview ----------

#[derive(Debug, Serialize, ToSchema)]
pub struct SourceRef {
    /// `local` or `http`
    pub kind: String,
    pub root_id: Option<Uuid>,
    pub rel_path: Option<String>,
    pub url: Option<String>,
    pub has_headers: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ParsedDto {
    /// `movie`, `episode` or `null`.
    pub kind: Option<String>,
    pub title: String,
    pub year: Option<u16>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    pub episode_end: Option<u16>,
    pub edition: Option<String>,
    pub resolution: Option<String>,
    pub source_tags: Vec<String>,
}

impl From<kinovna_extensions::parser::ParsedName> for ParsedDto {
    fn from(p: kinovna_extensions::parser::ParsedName) -> Self {
        Self {
            kind: p
                .kind_hint
                .and_then(|k| serde_json::to_value(k).ok())
                .and_then(|v| v.as_str().map(str::to_owned)),
            title: p.title,
            year: p.year,
            season: p.season,
            episode: p.episode,
            episode_end: p.episode_end,
            edition: p.edition,
            resolution: p.resolution,
            source_tags: p.source_tags,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct TargetDto {
    pub item_id: Uuid,
    pub title: String,
    pub season_number: Option<i16>,
    pub episode_number: Option<i16>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PreviewStream {
    pub index: i32,
    pub kind: String,
    pub codec: String,
    pub codec_commercial: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub channels: Option<i16>,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub hdr_formats: Vec<String>,
    pub is_default: bool,
    pub is_forced: bool,
    pub is_sdh: bool,
    pub is_commentary: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ExternalCandidate {
    pub root_id: Uuid,
    pub rel_path: String,
    /// `subtitle` or `audio`
    pub kind: String,
    pub codec: String,
    pub language: Option<String>,
    pub is_forced: bool,
    pub is_sdh: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SourcePreview {
    /// ID for `commit` (valid for 30 min). `null` if the analysis failed.
    pub preview_id: Option<Uuid>,
    pub ok: bool,
    pub error: Option<String>,
    pub source: SourceRef,
    pub file_name: Option<String>,
    pub size: Option<u64>,
    pub plain_size: Option<u64>,
    pub parsed: Option<ParsedDto>,
    /// Suggested assignment (for a series a specific episode).
    pub suggested_target: Option<TargetDto>,
    pub suggested_label: Option<String>,
    pub transform_id: Option<String>,
    pub rule_id: Option<Uuid>,
    pub container: Option<String>,
    pub duration_ms: Option<i64>,
    pub badges: Vec<String>,
    pub streams: Vec<PreviewStream>,
    /// Subtitle tracks suggested as forced (the user confirms).
    pub suggested_forced: Vec<i32>,
    /// External subtitles and audio with the same name base (local files only).
    pub external_tracks: Vec<ExternalCandidate>,
    /// Warning codes: `no_range`, `unknown_size`, `no_compatible_audio`, `mediainfo_unavailable`,
    /// `mediainfo_mismatch`, `already_in_library`.
    pub warnings: Vec<String>,
    /// Existing file in the library with the same path.
    pub existing_file_id: Option<Uuid>,
    /// Storage where the title (movie, series) has the most files – default target of "Move to library".
    pub library_root_id: Option<Uuid>,
}

impl SourcePreview {
    fn failed(source: SourceRef, error: String) -> Self {
        Self {
            preview_id: None,
            ok: false,
            error: Some(error),
            source,
            file_name: None,
            size: None,
            plain_size: None,
            parsed: None,
            suggested_target: None,
            suggested_label: None,
            transform_id: None,
            rule_id: None,
            container: None,
            duration_ms: None,
            badges: Vec::new(),
            streams: Vec::new(),
            suggested_forced: Vec::new(),
            external_tracks: Vec::new(),
            warnings: Vec::new(),
            existing_file_id: None,
            library_root_id: None,
        }
    }
}

/// Suggested version label from resolution and HDR ("4K DV", "4K HDR", "1080p").
pub fn suggest_label(s: &FileSummary) -> Option<String> {
    let all = badges(s);
    let resolution = all
        .first()
        .filter(|_| s.resolution_class.is_some())?
        .clone();
    let hdr = if s.hdr_formats.iter().any(|h| h.as_str() == "dv") {
        Some("DV")
    } else if s.hdr_formats.iter().any(|h| h.as_str() == "hdr10plus") {
        Some("HDR10+")
    } else if !s.hdr_formats.is_empty() {
        Some("HDR")
    } else {
        None
    };
    Some(match hdr {
        Some(h) => format!("{resolution} {h}"),
        None => resolution,
    })
}

fn source_ref(input: &SourceInput, rel_path: Option<&str>) -> SourceRef {
    match input {
        SourceInput::Local {
            root_id,
            rel_path: p,
            ..
        } => SourceRef {
            kind: "local".into(),
            root_id: Some(*root_id),
            rel_path: Some(rel_path.unwrap_or(p).to_owned()),
            url: None,
            has_headers: false,
        },
        SourceInput::Http { url, headers, .. } => SourceRef {
            kind: "http".into(),
            root_id: None,
            rel_path: None,
            url: Some(url.clone()),
            has_headers: !headers.is_empty(),
        },
        SourceInput::Link { source, input, .. } => SourceRef {
            kind: source.clone(),
            root_id: None,
            rel_path: None,
            url: input.get("link").and_then(Value::as_str).map(str::to_owned),
            has_headers: false,
        },
    }
}

/// Path from a URL for the name parser (decoded, without query).
fn url_path(url: &str) -> String {
    reqwest::Url::parse(url)
        .map(|u| {
            percent_encoding::percent_decode_str(u.path())
                .decode_utf8_lossy()
                .into_owned()
        })
        .unwrap_or_default()
}

/// Video files in a folder (recursively) or just the given file.
fn expand_local(root: &RootRow, rel_path: &str) -> AppResult<Vec<String>> {
    let rel = split_rel_path(rel_path)
        .map_err(|e| AppError::field("rel_path", e.to_string()))?
        .join("/");
    let mount = FsPath::new(&root.mount_path);
    let path =
        resolve_in_root(mount, &rel).map_err(|e| AppError::field("rel_path", e.to_string()))?;
    if !path.is_dir() {
        return Ok(vec![rel]);
    }
    let canonical_root = mount.canonicalize().map_err(|_| AppError::NotFound)?;
    Ok(walk_videos(&canonical_root, &path, MAX_DEPTH, &[])
        .into_iter()
        .map(|f| f.rel_path)
        .collect())
}

/// External subtitles/audio in the same folder with the same name base
/// ("Dune.2021.mkv" → "Dune.2021.cs.srt", "Dune.2021.cze.forced.srt").
pub(crate) fn find_external(root: &RootRow, rel_path: &str) -> Vec<ExternalCandidate> {
    let mount = FsPath::new(&root.mount_path);
    let Ok(file) = resolve_in_root(mount, rel_path) else {
        return Vec::new();
    };
    let Some(dir) = file.parent() else {
        return Vec::new();
    };
    let Some(stem) = file.file_stem().and_then(|s| s.to_str()).map(str::to_owned) else {
        return Vec::new();
    };
    let Ok(canonical_root) = mount.canonicalize() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&stem) else {
            continue;
        };
        let Some((tags, ext)) = rest.rsplit_once('.') else {
            continue;
        };
        let ext = ext.to_ascii_lowercase();
        let (kind, codec) =
            if let Some((_, c)) = SUBTITLE_EXTENSIONS.iter().find(|(e, _)| *e == ext) {
                ("subtitle", *c)
            } else if let Some((_, c)) = AUDIO_EXTENSIONS.iter().find(|(e, _)| *e == ext) {
                ("audio", *c)
            } else {
                continue;
            };
        let tokens: Vec<String> = tags
            .split(['.', '_', '-', ' '])
            .filter(|t| !t.is_empty())
            .map(str::to_lowercase)
            .collect();
        let Some(rel) = to_rel_path(&canonical_root, &dir.join(&name)) else {
            continue;
        };
        let language = tokens.iter().find_map(|t| lang::normalize(t)).or_else(|| {
            (kind == "subtitle")
                .then(|| guess_from_file(&dir.join(&name)))
                .flatten()
        });
        out.push(ExternalCandidate {
            root_id: root.id,
            rel_path: rel,
            kind: kind.into(),
            codec: codec.into(),
            language,
            is_forced: tokens.iter().any(|t| t == "forced"),
            is_sdh: tokens
                .iter()
                .any(|t| matches!(t.as_str(), "sdh" | "cc" | "hi")),
        });
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

/// Language of text subtitles by content (the file name does not state the language).
fn guess_from_file(path: &FsPath) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > subtitles::MAX_BYTES {
        return None;
    }
    let (text, _) = decode_text(&std::fs::read(path).ok()?);
    guess_language(&text).map(str::to_owned)
}

fn has_compatible_audio(probe: &ProbeResult) -> bool {
    let audio: Vec<_> = probe
        .analysis
        .streams
        .iter()
        .filter(|s| s.kind().as_str() == "audio")
        .collect();
    audio.is_empty()
        || audio
            .iter()
            .any(|s| COMPATIBLE_AUDIO.contains(&s.codec.as_str()))
}

struct Job {
    input: SourceInput,
    root: Option<RootRow>,
    rel_path: Option<String>,
    /// Who is adding (a service source is opened with their account).
    user: Option<Uuid>,
}

async fn manual_transform(
    state: &AppState,
    t: Option<&TransformInput>,
) -> AppResult<Option<ManualTransform>> {
    let Some(t) = t else { return Ok(None) };
    let config = match (&t.config, t.rule_id) {
        (Some(c), _) => c.clone(),
        (None, Some(rule_id)) => {
            let rule = kinovna_db::transforms::get(state.db(), rule_id)
                .await?
                .ok_or(AppError::NotFound)?;
            decrypt_config(state.secrets().current().keyring(), &rule.config)?
        }
        (None, None) => {
            return Err(AppError::field("transform", "provide a config or rule_id"));
        }
    };
    Ok(Some(ManualTransform {
        transform_id: t.transform_id.clone(),
        config,
    }))
}

/// Suggested file assignment (for a series by season and episode from the name).
fn suggest_target(
    item: &ItemRow,
    episodes: &[ItemRow],
    parsed: Option<&kinovna_extensions::parser::ParsedName>,
) -> Option<TargetDto> {
    let dto = |i: &ItemRow| TargetDto {
        item_id: i.id,
        title: i.title.clone(),
        season_number: i.season_number,
        episode_number: i.episode_number,
    };
    match item.kind.as_str() {
        "movie" | "episode" => Some(dto(item)),
        _ => {
            let p = parsed?;
            let episode = p.episode? as i16;
            let season = p
                .season
                .map(|s| s as i16)
                .or(item.season_number)
                .unwrap_or(1);
            crate::services::library::pick_episode(episodes, season, episode).map(dto)
        }
    }
}

async fn analyze_one(
    state: &AppState,
    item: &ItemRow,
    episodes: &[ItemRow],
    job: Job,
) -> SourcePreview {
    let source = source_ref(&job.input, job.rel_path.as_deref());
    match analyze_inner(state, item, episodes, &job).await {
        Ok(preview) => preview,
        Err(err) => SourcePreview::failed(source, error_message(err)),
    }
}

fn error_message(err: AppError) -> String {
    match err {
        AppError::Validation(errors) => errors
            .into_iter()
            .map(|e| e.message)
            .collect::<Vec<_>>()
            .join(", "),
        AppError::Internal(_) => "internal error".into(),
        other => other.to_string(),
    }
}

/// A movie file whose name carries a year that does not fit the title (The Hitcher 2007 added to the 1986 title)
/// is not added: it is a different movie. The tolerance is the one of automatic identification.
fn check_year(item: &ItemRow, parsed: Option<&kinovna_extensions::parser::ParsedName>) -> AppResult<()> {
    if item.kind != "movie" {
        return Ok(());
    }
    let title = item.year.and_then(|y| u16::try_from(y).ok());
    let Some(file) = parsed.and_then(|p| p.year) else {
        return Ok(());
    };
    if title.is_none() || crate::services::auto_import::year_fits(title, file, ItemKind::Movie) {
        return Ok(());
    }
    Err(AppError::field(
        "year",
        format!(
            "the file is a movie from {file}, this title is from {}; add it to the right title",
            title.unwrap_or_default()
        ),
    ))
}

async fn analyze_inner(
    state: &AppState,
    item: &ItemRow,
    episodes: &[ItemRow],
    job: &Job,
) -> AppResult<SourcePreview> {
    let (prepared, origin, parse_path): (Prepared, Origin, String) = match &job.input {
        SourceInput::Local { transform, .. } => {
            let root = job.root.as_ref().expect("local job has root");
            let rel = job.rel_path.clone().expect("local job has path");
            let manual = manual_transform(state, transform.as_ref()).await?;
            let prepared = sources::prepare_local(state, root, &rel, manual).await?;
            (
                prepared,
                Origin::Local {
                    root_id: root.id,
                    rel_path: rel.clone(),
                },
                rel,
            )
        }
        SourceInput::Http {
            url,
            headers,
            delivery_mode,
            transform,
        } => {
            let mode = delivery_mode.clone().unwrap_or_else(|| "proxy".into());
            let manual = manual_transform(state, transform.as_ref()).await?;
            let prepared = sources::prepare_http(state, url.trim(), headers, manual).await?;
            check_delivery(&mode, !headers.is_empty(), prepared.transform_id.is_some())?;
            let origin = Origin::Http {
                url: url.trim().to_owned(),
                headers: headers.clone(),
                delivery_mode: mode,
            };
            (prepared, origin, url_path(url))
        }
        SourceInput::Link {
            source,
            input,
            delivery_mode,
            transform,
        } => {
            // the player downloads a service file itself if possible (saves the server)
            let mode = delivery_mode.clone().unwrap_or_else(|| "redirect".into());
            let manual = manual_transform(state, transform.as_ref()).await?;
            let (prepared, link) =
                sources::prepare_link(state, source, job.user, input, manual).await?;
            check_delivery(
                &mode,
                !link.headers.is_empty(),
                prepared.transform_id.is_some(),
            )?;
            let name = link
                .file_name
                .clone()
                .unwrap_or_else(|| url_path(&link.url));
            let origin = Origin::Link {
                source: source.clone(),
                link,
                delivery_mode: mode,
            };
            (prepared, origin, name)
        }
    };
    let file_name = prepared.info.file_name.clone();
    let probe = analysis::run(state, Arc::clone(&prepared.source), file_name.as_deref())
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let plain_size = prepared.source.plain_size().await.ok();
    let quick_hash = match (&origin, prepared.info.size) {
        (Origin::Local { .. }, Some(size)) => {
            analysis::quick_hash(&prepared.source, size).await.ok()
        }
        _ => None,
    };
    let existing_file_id = match &origin {
        Origin::Local { root_id, rel_path } => {
            db_files::find_local(state.db(), *root_id, rel_path).await?
        }
        Origin::Http { .. } | Origin::Link { .. } => None,
    };

    let mut warnings: Vec<String> = prepared.info.warnings.clone();
    warnings.extend(probe.analysis.warnings.iter().cloned());
    if !has_compatible_audio(&probe) {
        warnings.push("no_compatible_audio".into());
    }
    if existing_file_id.is_some() {
        warnings.push("already_in_library".into());
    }
    let parsed = state.extensions().parse_name(&parse_path).await;
    check_year(item, parsed.as_ref())?;
    let external_tracks = match (&origin, &job.root) {
        (Origin::Local { rel_path, .. }, Some(root)) => find_external(root, rel_path),
        _ => Vec::new(),
    };
    let preview = state.previews().insert(Preview {
        id: Uuid::now_v7(),
        item_id: item.id,
        origin,
        source: Arc::clone(&prepared.source),
        info: prepared.info.clone(),
        transform_id: prepared.transform_id.clone(),
        rule_id: prepared.rule_id,
        manual_config: prepared.manual_config.clone(),
        quick_hash,
        plain_size,
        probe,
    });
    let probe = &preview.probe;
    Ok(SourcePreview {
        preview_id: Some(preview.id),
        ok: true,
        error: None,
        source: source_ref(&job.input, job.rel_path.as_deref()),
        file_name,
        size: prepared.info.size,
        plain_size,
        suggested_target: suggest_target(item, episodes, parsed.as_ref()),
        parsed: parsed.map(ParsedDto::from),
        suggested_label: suggest_label(&probe.summary),
        transform_id: prepared.transform_id,
        rule_id: prepared.rule_id,
        container: probe.analysis.container.clone(),
        duration_ms: probe.analysis.duration_ms,
        badges: badges(&probe.summary),
        streams: probe
            .analysis
            .streams
            .iter()
            .map(|s| PreviewStream {
                index: s.stream_index,
                kind: s.kind().as_str().to_owned(),
                codec: s.codec.clone(),
                codec_commercial: s.codec_commercial.clone(),
                language: s.language.clone(),
                title: s.title.clone(),
                channels: s.channels,
                width: s.width,
                height: s.height,
                hdr_formats: s
                    .hdr_formats
                    .iter()
                    .map(|h| h.as_str().to_owned())
                    .collect(),
                is_default: s.is_default,
                is_forced: s.is_forced,
                is_sdh: s.is_sdh,
                is_commentary: s.is_commentary,
            })
            .collect(),
        suggested_forced: probe.analysis.suggested_forced.clone(),
        external_tracks,
        warnings,
        existing_file_id,
        library_root_id: None,
    })
}

/// `redirect` only for HTTP sources without headers and without a transform (spec 5.11, 5.24).
fn check_delivery(mode: &str, has_headers: bool, has_transform: bool) -> AppResult<()> {
    match mode {
        "proxy" => Ok(()),
        "redirect" if has_headers => Err(AppError::field(
            "delivery_mode",
            "redirect is not possible for a source with headers",
        )),
        "redirect" if has_transform => Err(AppError::field(
            "delivery_mode",
            "redirect is not possible for a source with a transform",
        )),
        "redirect" => Ok(()),
        _ => Err(AppError::field(
            "delivery_mode",
            "allowed values: proxy, redirect",
        )),
    }
}

async fn load_item(state: &AppState, id: Uuid) -> AppResult<ItemRow> {
    items::get(state.db(), id).await?.ok_or(AppError::NotFound)
}

async fn episodes_for(state: &AppState, item: &ItemRow) -> AppResult<Vec<ItemRow>> {
    Ok(match item.kind.as_str() {
        "series" => items::episodes_of_series(state.db(), item.id).await?,
        "season" => items::children(state.db(), item.id).await?,
        _ => Vec::new(),
    })
}

/// Service source supported by an installed plugin (tab in adding files).
#[derive(Debug, Serialize, ToSchema)]
pub struct LinkSourceDto {
    /// Source ID (from the plugin).
    pub id: String,
    pub name: String,
    pub description: String,
    /// Hint for the links field.
    pub placeholder: String,
    /// Files may be password-protected.
    pub password: bool,
}

/// Sources from services provided by installed plugins.
#[utoipa::path(
    get,
    path = "/admin/link-sources",
    tag = TAG,
    security(("bearer" = [])),
    responses((status = 200, body = Vec<LinkSourceDto>))
)]
pub async fn link_sources(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryAdd>,
) -> Json<Vec<LinkSourceDto>> {
    Json(
        links::sources(&state)
            .into_iter()
            .map(|s| LinkSourceDto {
                id: s.id,
                name: s.name,
                description: s.description,
                placeholder: s.placeholder,
                password: s.password,
            })
            .collect(),
    )
}

/// Source analysis for an item: ffprobe + MediaInfo, suggested mapping to episodes, label
/// and external subtitles. The result is kept for 30 minutes under `preview_id`.
#[utoipa::path(
    post,
    path = "/admin/items/{id}/sources/analyze",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = AnalyzeRequest,
    responses((status = 200, body = Vec<SourcePreview>), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn analyze(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryAdd>,
    Path(id): Path<Uuid>,
    Json(req): Json<AnalyzeRequest>,
) -> AppResult<Json<Vec<SourcePreview>>> {
    let item = load_item(&state, id).await?;
    Ok(Json(
        analyze_sources(&state, Some(admin.user_id), &item, req.sources).await?,
    ))
}

/// Source analysis for an item (manual adding and import on behalf of a plugin).
pub async fn analyze_sources(
    state: &AppState,
    user: Option<Uuid>,
    item: &ItemRow,
    sources: Vec<SourceInput>,
) -> AppResult<Vec<SourcePreview>> {
    if sources.is_empty() {
        return Err(AppError::field("sources", "provide at least one source"));
    }
    let episodes = episodes_for(state, item).await?;
    let mut root_cache: HashMap<Uuid, RootRow> = HashMap::new();
    let mut jobs = Vec::new();
    for input in sources {
        match &input {
            SourceInput::Local {
                root_id, rel_path, ..
            } => {
                if !root_cache.contains_key(root_id) {
                    let root = roots::get(state.db(), *root_id)
                        .await?
                        .ok_or_else(|| AppError::field("root_id", "storage root does not exist"))?;
                    root_cache.insert(*root_id, root);
                }
                let root = root_cache[root_id].clone();
                for rel in expand_local(&root, rel_path)? {
                    jobs.push(Job {
                        input: input.clone(),
                        root: Some(root.clone()),
                        rel_path: Some(rel),
                        user,
                    });
                }
            }
            SourceInput::Http { .. } | SourceInput::Link { .. } => jobs.push(Job {
                input,
                root: None,
                rel_path: None,
                user,
            }),
        }
    }
    let concurrency = state.settings().snapshot().int(keys::JOBS_PROBE).max(1) as usize;
    let mut previews: Vec<SourcePreview> = stream::iter(jobs)
        .map(|job| analyze_one(state, item, &episodes, job))
        .buffered(concurrency)
        .collect()
        .await;
    let library_root = crate::services::library_move::title_root(state, item).await;
    for p in &mut previews {
        p.library_root_id = library_root;
    }
    Ok(previews)
}

// ---------- confirmation ----------

#[derive(Debug, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExternalInput {
    Local {
        root_id: Uuid,
        rel_path: String,
        language: Option<String>,
        #[serde(default)]
        forced: bool,
        title: Option<String>,
    },
    /// Subtitles from an HTTP link are downloaded into `data_dir/subs/`.
    Http {
        url: String,
        language: Option<String>,
        #[serde(default)]
        forced: bool,
        title: Option<String>,
    },
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CommitSource {
    pub preview_id: Uuid,
    /// Movie or episode (required for a series unless suggested).
    pub target_item_id: Option<Uuid>,
    pub label: Option<String>,
    #[serde(default)]
    pub external_tracks: Vec<ExternalInput>,
    /// Queue generation of a compatible audio track (EAC3).
    #[serde(default)]
    pub generate_compat_audio: bool,
    /// Indexes of subtitle tracks to mark as forced (confirming the suggestion).
    #[serde(default)]
    pub forced_streams: Vec<i32>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CommitRequest {
    pub sources: Vec<CommitSource>,
    /// Lock the item's metadata.
    pub lock_metadata: Option<bool>,
    /// "Move to library": storage files are moved in the background after adding into the title's folder
    /// on this storage (`Shows/Name (year)/Season 01`, `Movies/Name (year)`).
    #[serde(default)]
    pub move_to_root: Option<Uuid>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct CommittedFile {
    pub preview_id: Uuid,
    pub file_id: Uuid,
    pub item_id: Uuid,
    /// Queued `gen_audio` job (if requested and makes sense).
    pub gen_audio_job: Option<Uuid>,
}

pub(crate) fn codec_for(name: &str) -> Option<(&'static str, &'static str)> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    SUBTITLE_EXTENSIONS
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, c)| ("subtitle", *c))
        .or_else(|| {
            AUDIO_EXTENSIONS
                .iter()
                .find(|(e, _)| *e == ext)
                .map(|(_, c)| ("audio", *c))
        })
}

/// Prepares external tracks (local ones verified, HTTP ones downloaded) outside the transaction.
pub(crate) async fn prepare_external(
    state: &AppState,
    file_id: Uuid,
    inputs: &[ExternalInput],
) -> AppResult<Vec<ExternalTrackRow>> {
    let mut out = Vec::new();
    for input in inputs {
        match input {
            ExternalInput::Local {
                root_id,
                rel_path,
                language,
                forced,
                title,
            } => {
                let root = roots::get(state.db(), *root_id).await?.ok_or_else(|| {
                    AppError::field("external_tracks", "storage root does not exist")
                })?;
                let rel = split_rel_path(rel_path)
                    .map_err(|e| AppError::field("external_tracks", e.to_string()))?
                    .join("/");
                let path = resolve_in_root(FsPath::new(&root.mount_path), &rel)
                    .map_err(|e| AppError::field("external_tracks", e.to_string()))?;
                let (kind, codec) = codec_for(&rel)
                    .ok_or_else(|| AppError::field("external_tracks", "unsupported format"))?;
                out.push(ExternalTrackRow {
                    id: Uuid::now_v7(),
                    media_file_id: file_id,
                    kind: kind.into(),
                    source: "library".into(),
                    provider: None,
                    root_id: Some(root.id),
                    path: rel,
                    codec: codec.into(),
                    language: language.as_deref().and_then(lang::normalize).or_else(|| {
                        (kind == "subtitle")
                            .then(|| guess_from_file(&path))
                            .flatten()
                    }),
                    title: title.clone(),
                    is_forced: *forced,
                    derived_from_stream: None,
                });
            }
            ExternalInput::Http {
                url,
                language,
                forced,
                title,
            } => {
                let (kind, codec) = codec_for(&url_path(url))
                    .filter(|(k, _)| *k == "subtitle")
                    .ok_or_else(|| {
                        AppError::field(
                            "external_tracks",
                            "only subtitles (srt, ass, vtt) can be added from a link",
                        )
                    })?;
                let prepared =
                    sources::prepare_http(state, url.trim(), &BTreeMap::new(), None).await?;
                if prepared.info.size.is_some_and(|s| s > MAX_SUBTITLE_BYTES) {
                    return Err(AppError::field(
                        "external_tracks",
                        "subtitle file is too large",
                    ));
                }
                let stream = prepared
                    .source
                    .provider
                    .open(
                        &prepared.source.stored,
                        Some(ByteRange {
                            start: 0,
                            end: Some(MAX_SUBTITLE_BYTES - 1),
                        }),
                    )
                    .await
                    .map_err(|e| sources::ext_error("external_tracks", e))?;
                let bytes = collect(stream).await.map_err(AppError::internal)?;
                let ext = url_path(url)
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                // text subtitles are stored in UTF-8 (CP1250 / ISO-8859-2 is converted)
                let rel = subtitles::store(state, &ext, codec, &bytes).await?;
                out.push(ExternalTrackRow {
                    id: Uuid::now_v7(),
                    media_file_id: file_id,
                    kind: kind.into(),
                    source: "http".into(),
                    provider: None,
                    root_id: None,
                    path: rel,
                    codec: codec.into(),
                    language: language.as_deref().and_then(lang::normalize),
                    title: title.clone().or_else(|| prepared.info.file_name.clone()),
                    is_forced: *forced,
                    derived_from_stream: None,
                });
            }
        }
    }
    Ok(out)
}

/// Source track for compatible audio: the default (or first) incompatible audio track.
fn compat_audio_stream(probe: &ProbeResult) -> Option<i32> {
    let audio: Vec<_> = probe
        .analysis
        .streams
        .iter()
        .filter(|s| s.kind().as_str() == "audio" && !s.is_commentary)
        .collect();
    let pick = audio
        .iter()
        .find(|s| s.is_default)
        .or_else(|| audio.first())?;
    (!COMPATIBLE_AUDIO.contains(&pick.codec.as_str())).then_some(pick.stream_index)
}

/// Confirms previews: in a single transaction saves files, tracks and external tracks,
/// optionally queues `gen_audio` and locks metadata.
#[utoipa::path(
    post,
    path = "/admin/items/{id}/sources/commit",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = CommitRequest,
    responses(
        (status = 201, body = Vec<CommittedFile>),
        (status = 409, body = Problem, description = "File is already in the library"),
        (status = 422, body = Problem, description = "Invalid or expired preview, or wrong target"),
    )
)]
pub async fn commit(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryAdd>,
    Path(id): Path<Uuid>,
    Json(req): Json<CommitRequest>,
) -> AppResult<(StatusCode, Json<Vec<CommittedFile>>)> {
    let item = load_item(&state, id).await?;
    if let Some(root) = req.move_to_root {
        crate::services::library_move::check_root(&state, root)
            .await
            .map_err(AppError::BadRequest)?;
    }
    let result = commit_sources(&state, Some(admin.user_id), &item, &req).await?;
    if let Some(root) = req.move_to_root {
        crate::services::library_move::spawn(
            state.clone(),
            root,
            result.iter().map(|f| f.file_id).collect(),
        );
    }
    Ok((StatusCode::CREATED, Json(result)))
}

/// Confirms an item's previews (`actor` = who added the files, `None` for a plugin).
pub async fn commit_sources(
    state: &AppState,
    actor: Option<Uuid>,
    item: &ItemRow,
    req: &CommitRequest,
) -> AppResult<Vec<CommittedFile>> {
    if req.sources.is_empty() {
        return Err(AppError::field("sources", "provide at least one preview"));
    }
    let keyring = state.secrets().current().keyring().clone();
    let episodes = episodes_for(state, item).await?;
    let now = OffsetDateTime::now_utc();

    // preparation outside the transaction (subtitle download, target validation)
    let mut planned = Vec::new();
    for src in &req.sources {
        let preview = state
            .previews()
            .get(src.preview_id)
            .filter(|p| p.item_id == item.id)
            .ok_or_else(|| {
                AppError::field(
                    "preview_id",
                    "preview does not exist or has expired; run the analysis again",
                )
            })?;
        let parsed = match &preview.origin {
            Origin::Local { rel_path, .. } => state.extensions().parse_name(rel_path).await,
            Origin::Http { url, .. } => state.extensions().parse_name(&url_path(url)).await,
            Origin::Link { link, .. } => {
                state
                    .extensions()
                    .parse_name(link.file_name.as_deref().unwrap_or_default())
                    .await
            }
        };
        check_year(item, parsed.as_ref())?;
        let target_id = match src.target_item_id {
            Some(t) => t,
            None => {
                suggest_target(item, &episodes, parsed.as_ref())
                    .map(|t| t.item_id)
                    .ok_or_else(|| {
                        AppError::field("target_item_id", "select the episode this file belongs to")
                    })?
            }
        };
        let target = check_target(state, item, target_id).await?;
        let file_id = Uuid::now_v7();
        let external = prepare_external(state, file_id, &src.external_tracks).await?;
        planned.push((src, preview, target, file_id, external));
    }

    let mut tx = state.db().begin().await?;
    let mut result = Vec::new();
    for (src, preview, target, file_id, external) in planned {
        let (root_id, rel_path, url, headers, delivery_mode) = match &preview.origin {
            Origin::Local { root_id, rel_path } => {
                if db_files::find_local(&mut *tx, *root_id, rel_path)
                    .await?
                    .is_some()
                {
                    return Err(AppError::Conflict(format!(
                        "file {rel_path} is already in the library"
                    )));
                }
                (
                    Some(*root_id),
                    Some(rel_path.clone()),
                    None,
                    None,
                    "proxy".to_owned(),
                )
            }
            Origin::Http {
                url,
                headers,
                delivery_mode,
            } => {
                let encrypted = (!headers.is_empty()).then(|| {
                    encrypt_config(
                        &keyring,
                        &serde_json::to_value(headers).expect("headers serialize"),
                    )
                });
                (
                    None,
                    None,
                    Some(url.clone()),
                    encrypted,
                    delivery_mode.clone(),
                )
            }
            // link in the service (file page), the direct link is not stored – valid for a limited time
            Origin::Link {
                link,
                delivery_mode,
                ..
            } => (
                None,
                None,
                link.page_url.clone(),
                None,
                delivery_mode.clone(),
            ),
        };
        let (source_kind, source_config) = match &preview.origin {
            Origin::Link { source, link, .. } => (
                links::LINK.to_owned(),
                Some(links::stored_config(&keyring, source, link)),
            ),
            _ => (preview.source.stored.kind.clone(), None),
        };
        let probe = &preview.probe;
        let label = src
            .label
            .clone()
            .map(|l| l.trim().chars().take(64).collect::<String>())
            .filter(|l| !l.is_empty())
            .or_else(|| suggest_label(&probe.summary));
        // scan finding is resolved
        if let (Some(root_id), Some(rel_path)) = (root_id, rel_path.as_deref()) {
            pending::delete_path(&mut *tx, root_id, rel_path).await?;
        }
        db_media::insert_file(
            &mut tx,
            &NewFile {
                // "Recently added" = when the file arrived in Kinovna (not the file's time on disk)
                added_at: None,
                id: file_id,
                media_item_id: target.id,
                source_kind,
                root_id,
                rel_path,
                url,
                http_headers: headers,
                delivery_mode,
                supports_range: preview.info.supports_range,
                source_config,
                etag: preview.info.etag.clone(),
                transform_id: preview.transform_id.clone(),
                transform_config: preview
                    .manual_config
                    .as_ref()
                    .map(|c| encrypt_config(&keyring, c)),
                transform_rule_id: preview.rule_id,
                label,
                size: preview.info.size.map(|s| s as i64),
                plain_size: preview
                    .plain_size
                    .filter(|p| Some(*p) != preview.info.size)
                    .map(|p| p as i64),
                mtime: preview
                    .info
                    .modified_at
                    .and_then(|t| OffsetDateTime::from_unix_timestamp(t).ok()),
                quick_hash: preview.quick_hash.map(|h| h.to_vec()),
                container: probe.analysis.container.clone(),
                duration_ms: probe.analysis.duration_ms,
                bitrate: probe.analysis.bitrate,
                probe: probe.ffprobe.clone(),
                mediainfo: probe.mediainfo.clone(),
                summary: analysis::summary_row(&probe.summary),
                now,
            },
        )
        .await?;
        let rows = analysis::stream_rows(file_id, &probe.analysis);
        db_media::replace_streams(&mut tx, file_id, &rows).await?;
        for index in &src.forced_streams {
            let stream = rows
                .iter()
                .find(|r| r.stream_index == *index && r.kind == "subtitle")
                .ok_or_else(|| {
                    AppError::field(
                        "forced_streams",
                        format!("track {index} is not a subtitle track"),
                    )
                })?;
            db_files::set_override(&mut *tx, stream.id, "is_forced", &json!(true), now).await?;
        }
        for track in &external {
            db_files::insert_external_track(&mut *tx, track).await?;
        }
        let gen_audio_job = match (src.generate_compat_audio, compat_audio_stream(probe)) {
            (true, Some(stream_index)) => Some(
                kinovna_db::jobs::enqueue(
                    &mut *tx,
                    sidecar::GEN_AUDIO,
                    &sidecar::payload(file_id, stream_index),
                    now,
                )
                .await?,
            ),
            _ => None,
        };
        result.push(CommittedFile {
            preview_id: preview.id,
            file_id,
            item_id: target.id,
            gen_audio_job,
        });
    }
    if req.lock_metadata == Some(true) {
        items::set_locked(&mut *tx, item.id, true, now).await?;
    }
    tx.commit().await?;

    for r in &result {
        state.previews().remove(r.preview_id);
        state.events().publish(
            actor,
            EventPayload::FileAdded {
                item_id: r.item_id,
                file_id: r.file_id,
            },
        );
    }
    Ok(result)
}

// ---------- source edits ----------

async fn load_file(state: &AppState, id: Uuid) -> AppResult<FileRow> {
    db_files::file(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)
}

async fn version(state: &AppState, file_id: Uuid) -> AppResult<VersionDto> {
    let file = load_file(state, file_id).await?;
    let versions = Versions::load(state, &[file.media_item_id]).await?;
    let f = versions
        .files
        .iter()
        .find(|f| f.id == file_id)
        .ok_or(AppError::NotFound)?;
    Ok(versions.version(f, true))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct UpdateFile {
    pub label: Option<String>,
    /// `proxy` or `redirect` (HTTP only without headers and transform).
    pub delivery_mode: Option<String>,
    /// New HTTP headers (replace the original ones; an empty object deletes them).
    pub headers: Option<BTreeMap<String, String>>,
    /// Move to another item (movie or episode).
    pub media_item_id: Option<Uuid>,
}

/// Source edit: label, delivery method, headers, move to another item.
#[utoipa::path(
    put,
    path = "/admin/files/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = UpdateFile,
    responses((status = 200, body = VersionDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn update_file(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    Json(req): Json<UpdateFile>,
) -> AppResult<Json<VersionDto>> {
    let mut file = load_file(&state, id).await?;
    if let Some(label) = req.label {
        file.label =
            Some(label.trim().chars().take(64).collect::<String>()).filter(|l| !l.is_empty());
    }
    if let Some(headers) = &req.headers {
        if file.source_kind != sources::HTTP {
            return Err(AppError::field(
                "headers",
                "only an HTTP source can have headers",
            ));
        }
        sources::check_headers(headers)?;
        let keyring = state.secrets().current().keyring().clone();
        file.http_headers = (!headers.is_empty()).then(|| {
            encrypt_config(
                &keyring,
                &serde_json::to_value(headers).expect("headers serialize"),
            )
        });
    }
    if let Some(mode) = req.delivery_mode {
        if file.source_kind != sources::HTTP && file.source_kind != links::LINK && mode != "proxy" {
            return Err(AppError::field(
                "delivery_mode",
                "redirect only applies to an HTTP source or a file from a service",
            ));
        }
        file.delivery_mode = mode;
    }
    check_delivery(
        &file.delivery_mode,
        file.http_headers.is_some(),
        file.transform_id.is_some(),
    )?;
    if let Some(target) = req.media_item_id {
        let target = items::get(state.db(), target)
            .await?
            .filter(|t| matches!(t.kind.as_str(), "movie" | "episode"))
            .ok_or_else(|| {
                AppError::field(
                    "media_item_id",
                    "a file can only be moved to a movie or episode",
                )
            })?;
        file.media_item_id = target.id;
    }
    db_files::update_file(state.db(), &file).await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(Json(version(&state, id).await?))
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DeleteFileQuery {
    /// Also delete the file from disk (with external tracks, images and NFO next to the video that no other version
    /// uses).
    /// Additionally requires the `library.delete_files` permission and writable storage.
    #[serde(default)]
    pub delete_from_disk: bool,
}

/// Removes a source from the library; the file on disk stays unless explicitly deleted
/// (`delete_from_disk`).
#[utoipa::path(
    delete,
    path = "/admin/files/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), DeleteFileQuery),
    responses((status = 204), (status = 400, body = Problem), (status = 403, body = Problem), (status = 404, body = Problem))
)]
pub async fn delete_file(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryDelete>,
    Path(id): Path<Uuid>,
    Query(q): Query<DeleteFileQuery>,
) -> AppResult<StatusCode> {
    let file = load_file(&state, id).await?;
    if q.delete_from_disk {
        if !admin.can(kinovna_domain::permissions::keys::LIBRARY_DELETE_FILES) {
            return Err(AppError::Forbidden);
        }
        delete_from_disk(&state, &file).await?;
        tracing::info!(
            user = %admin.user_id,
            file = %id,
            path = file.rel_path.as_deref().unwrap_or(""),
            "version deleted from the library and the disk"
        );
    }
    db_files::delete_file(state.db(), id).await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(StatusCode::NO_CONTENT)
}

/// Deletes the version's video from storage and then the external tracks, images and NFO next to it that no other
/// version uses.
/// A video that is no longer on disk is skipped; if deleting the video fails, nothing is deleted.
async fn delete_from_disk(state: &AppState, file: &FileRow) -> AppResult<()> {
    use kinovna_extensions::ExtError;
    use kinovna_extensions::files::FilesHost;

    use crate::services::host_files::HostFiles;

    const ORIGIN: &str = "library";
    let (Some(root_id), Some(rel), "local") = (
        file.root_id,
        file.rel_path.as_deref(),
        file.source_kind.as_str(),
    ) else {
        return Err(AppError::BadRequest(
            "only files in a storage root can be deleted from the disk".into(),
        ));
    };
    let shared = db_files::path_used_elsewhere(state.db(), root_id, rel, file.id).await?;
    if shared {
        return Err(AppError::BadRequest(format!(
            "{rel}: another version uses the same file"
        )));
    }
    let tracks = db_files::external_tracks(state.db(), &[file.id]).await?;
    let host = HostFiles(state.clone());
    match host.delete(ORIGIN, root_id, rel, false).await {
        Ok(()) | Err(ExtError::NotFound) => {}
        Err(e) => return Err(AppError::BadRequest(format!("{rel}: {e}"))),
    }
    for track in tracks.iter().filter(|t| t.root_id == Some(root_id)) {
        if db_files::path_used_elsewhere(state.db(), root_id, &track.path, file.id).await? {
            continue;
        }
        match host.delete(ORIGIN, root_id, &track.path, false).await {
            Ok(()) | Err(ExtError::NotFound) => {}
            Err(e) => {
                tracing::warn!(file = %file.id, track = %track.path, error = %e, "external track not deleted");
            }
        }
    }
    // images and NFO named after the video (`Film-thumb.jpg`, `Film.nfo`…) that are not library tracks
    let (dir, name) = rel.rsplit_once('/').unwrap_or(("", rel));
    let entries = host.list(root_id, dir).await.unwrap_or_default();
    for path in own_sidecars(&entries, name) {
        if db_files::path_used_elsewhere(state.db(), root_id, path, file.id).await? {
            continue;
        }
        if let Err(e) = host.delete(ORIGIN, root_id, path, false).await {
            tracing::warn!(file = %file.id, sidecar = %path, error = %e, "sidecar not deleted");
        }
    }
    Ok(())
}

/// Files next to the video `name` named after it (`Film.nfo`, `Film-thumb.jpg`, `Film.cs.srt`). A file that
/// matches another video in the folder with a longer name (`Film.2160p.mkv` → `Film.2160p-thumb.jpg`)
/// belongs to that one.
fn own_sidecars<'a>(
    entries: &'a [kinovna_extensions::files::FileEntry],
    name: &str,
) -> Vec<&'a str> {
    use crate::services::scan::is_video;

    fn stem(name: &str) -> &str {
        name.rsplit_once('.').map_or(name, |(s, _)| s)
    }
    fn belongs(file: &str, stem: &str) -> bool {
        file.len() > stem.len()
            && file.starts_with(stem)
            && file[stem.len()..].starts_with(['.', '-'])
    }
    let own = stem(name);
    entries
        .iter()
        .filter(|e| !e.dir && e.name != name && !is_video(&e.name) && belongs(&e.name, own))
        .filter(|e| {
            !entries.iter().any(|v| {
                let other = stem(&v.name);
                !v.dir
                    && v.name != name
                    && is_video(&v.name)
                    && other.len() >= own.len()
                    && belongs(&e.name, other)
            })
        })
        .map(|e| e.path.as_str())
        .collect()
}

/// Re-reads the source and analyzes it; saves new tracks (manual edits stay) and the summary.
pub(crate) async fn reanalyze_file(state: &AppState, file: &FileRow) -> AppResult<()> {
    let source = sources::resolve_file(state, file).await?;
    let info = sources::revalidate(&source).await?;
    // new size/ETag (cache headers by the new version)
    let source = Arc::new(kinovna_media::source::ResolvedSource {
        provider: Arc::clone(&source.provider),
        stored: kinovna_extensions::source::StoredSource {
            size: info.size,
            etag: info.etag.clone().or_else(|| {
                Some(format!(
                    "{}:{}",
                    info.size.unwrap_or_default(),
                    info.modified_at.unwrap_or_default()
                ))
            }),
            ..source.stored.clone()
        },
        transform: source.transform.clone(),
    });
    let file_name = info.file_name.clone().or_else(|| {
        file.rel_path
            .as_deref()
            .and_then(|p| p.rsplit('/').next())
            .map(str::to_owned)
    });
    let probe = analysis::run(state, Arc::clone(&source), file_name.as_deref())
        .await
        .map_err(|e| AppError::BadRequest(e.to_string()))?;
    let plain_size = source.plain_size().await.ok();
    let quick_hash = match (file.source_kind.as_str(), info.size) {
        (sources::LOCAL, Some(size)) => analysis::quick_hash(&source, size).await.ok(),
        _ => None,
    };
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    db_files::update_analysis(
        &mut *tx,
        file.id,
        &AnalysisUpdate {
            size: info.size.map(|s| s as i64),
            plain_size: plain_size
                .filter(|p| Some(*p) != info.size)
                .map(|p| p as i64),
            supports_range: info.supports_range,
            etag: info.etag.as_deref(),
            mtime: info
                .modified_at
                .and_then(|t| OffsetDateTime::from_unix_timestamp(t).ok()),
            quick_hash: quick_hash.as_ref().map(|h| &h[..]),
            container: probe.analysis.container.as_deref(),
            duration_ms: probe.analysis.duration_ms,
            bitrate: probe.analysis.bitrate,
            probe: &probe.ffprobe,
            mediainfo: probe.mediainfo.as_ref(),
            now,
        },
    )
    .await?;
    db_files::upsert_streams(
        &mut tx,
        file.id,
        &analysis::stream_rows(file.id, &probe.analysis),
    )
    .await?;
    tx.commit().await?;
    analysis::recompute_summary(state, file.id, probe.analysis.chapters_count).await?;
    Ok(())
}

/// Re-run ffprobe + MediaInfo. Manual track edits stay.
#[utoipa::path(
    post,
    path = "/admin/files/{id}/reanalyze",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = VersionDto), (status = 400, body = Problem), (status = 404, body = Problem))
)]
pub async fn reanalyze(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<VersionDto>> {
    let file = load_file(&state, id).await?;
    reanalyze_file(&state, &file).await?;
    external::sync_file(&state, &file).await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(Json(version(&state, id).await?))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RelinkRequest {
    /// File in a storage root (local sources).
    Local { root_id: Uuid, rel_path: String },
    /// New URL (HTTP sources; headers stay).
    Http { url: String },
}

/// New location of a file after a move (server spec 5.17). The state returns to `ok`; if the
/// content differs (`quick_hash`), the file is analyzed again. Watch history, metadata and manual
/// track edits stay.
#[utoipa::path(
    post,
    path = "/admin/files/{id}/relink",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = RelinkRequest,
    responses(
        (status = 200, body = VersionDto),
        (status = 404, body = Problem),
        (status = 409, body = Problem, description = "Another library file uses the path"),
        (status = 422, body = Problem)
    )
)]
pub async fn relink(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    Json(req): Json<RelinkRequest>,
) -> AppResult<Json<VersionDto>> {
    let file = load_file(&state, id).await?;
    let target = match req {
        RelinkRequest::Local { root_id, rel_path } => RelinkTarget::Local { root_id, rel_path },
        RelinkRequest::Http { url } => RelinkTarget::Url(url),
    };
    if moves::relink(&state, &file, target).await? {
        let file = load_file(&state, id).await?;
        reanalyze_file(&state, &file).await?;
    }
    Ok(Json(version(&state, id).await?))
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LocateQuery {
    /// Words from the folder or file name (case and diacritics do not matter).
    pub q: String,
}

/// Looks for a new location of a missing file in all storage roots (by words from the name)
/// and among findings with the same size. Best first: same content, same size.
#[utoipa::path(
    get,
    path = "/admin/files/{id}/locate",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path), LocateQuery),
    responses(
        (status = 200, body = moves::LocateResult),
        (status = 404, body = Problem),
        (status = 422, body = Problem)
    )
)]
pub async fn locate(
    State(state): State<AppState>,
    _admin: Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    axum::extract::Query(q): axum::extract::Query<LocateQuery>,
) -> AppResult<Json<moves::LocateResult>> {
    let file = load_file(&state, id).await?;
    if file.source_kind != "local" {
        return Err(AppError::field("q", "only local files can be searched for"));
    }
    Ok(Json(moves::locate(&state, &file, &q.q).await?))
}

/// External subtitles and audio next to the file (same name base) that are not attached yet.
/// Empty for sources outside the library (HTTP).
#[utoipa::path(
    get,
    path = "/admin/files/{id}/external-candidates",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Vec<ExternalCandidate>), (status = 404, body = Problem))
)]
pub async fn external_candidates(
    State(state): State<AppState>,
    _admin: Allowed<perm::SubtitlesUpload>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<Vec<ExternalCandidate>>> {
    let file = load_file(&state, id).await?;
    let (Some(root_id), Some(rel_path)) = (file.root_id, file.rel_path.as_deref()) else {
        return Ok(Json(Vec::new()));
    };
    let Some(root) = roots::get(state.db(), root_id).await? else {
        return Ok(Json(Vec::new()));
    };
    let attached = db_files::external_tracks(state.db(), &[id]).await?;
    let found = find_external(&root, rel_path)
        .into_iter()
        .filter(|c| {
            !attached
                .iter()
                .any(|t| t.root_id == Some(c.root_id) && t.path == c.rel_path)
        })
        .collect();
    Ok(Json(found))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AddExternalRequest {
    /// Library files or subtitles from a link (downloaded and stored in UTF-8).
    pub tracks: Vec<ExternalInput>,
}

/// Attaches external subtitles or audio to an existing version.
#[utoipa::path(
    post,
    path = "/admin/files/{id}/external-tracks",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = AddExternalRequest,
    responses((status = 200, body = VersionDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn add_external_tracks(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::SubtitlesUpload>,
    Path(id): Path<Uuid>,
    Json(req): Json<AddExternalRequest>,
) -> AppResult<Json<VersionDto>> {
    let file = load_file(&state, id).await?;
    if req.tracks.is_empty() {
        return Err(AppError::field("tracks", "provide at least one track"));
    }
    let tracks = prepare_external(&state, id, &req.tracks).await?;
    let mut tx = state.db().begin().await?;
    for track in &tracks {
        db_files::insert_external_track(&mut *tx, track).await?;
    }
    tx.commit().await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(Json(version(&state, id).await?))
}

/// Sets a source's transform. The file is analyzed again right away; if it cannot be read
/// after the transform, the change is not saved.
#[utoipa::path(
    put,
    path = "/admin/files/{id}/transform",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = TransformInput,
    responses((status = 200, body = VersionDto), (status = 400, body = Problem), (status = 404, body = Problem))
)]
pub async fn set_transform(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    Json(req): Json<TransformInput>,
) -> AppResult<Json<VersionDto>> {
    let original = load_file(&state, id).await?;
    if state.extensions().transform(&req.transform_id).is_none() {
        return Err(AppError::field("transform_id", "unknown transform"));
    }
    if original.delivery_mode == "redirect" {
        return Err(AppError::field(
            "delivery_mode",
            "a source with a transform cannot be delivered via redirect",
        ));
    }
    let keyring = state.secrets().current().keyring().clone();
    let mut file = original.clone();
    file.transform_id = Some(req.transform_id.clone());
    match (&req.config, req.rule_id) {
        (Some(config), _) if config.is_object() => {
            file.transform_config = Some(encrypt_config(&keyring, config));
            file.transform_rule_id = None;
        }
        (None, Some(rule_id)) => {
            kinovna_db::transforms::get(state.db(), rule_id)
                .await?
                .ok_or(AppError::NotFound)?;
            file.transform_config = None;
            file.transform_rule_id = Some(rule_id);
        }
        _ => {
            return Err(AppError::field(
                "config",
                "provide a config (object) or rule_id",
            ));
        }
    }
    apply_transform_change(&state, admin.user_id, original, file).await
}

/// Removes a source's transform (the file is analyzed again).
#[utoipa::path(
    delete,
    path = "/admin/files/{id}/transform",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = VersionDto), (status = 400, body = Problem), (status = 404, body = Problem))
)]
pub async fn delete_transform(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
) -> AppResult<Json<VersionDto>> {
    let original = load_file(&state, id).await?;
    let mut file = original.clone();
    file.transform_id = None;
    file.transform_config = None;
    file.transform_rule_id = None;
    apply_transform_change(&state, admin.user_id, original, file).await
}

async fn apply_transform_change(
    state: &AppState,
    user_id: Uuid,
    original: FileRow,
    file: FileRow,
) -> AppResult<Json<VersionDto>> {
    db_files::update_file(state.db(), &file).await?;
    if let Err(err) = reanalyze_file(state, &file).await {
        db_files::update_file(state.db(), &original).await?;
        return Err(err);
    }
    state.events().publish(
        Some(user_id),
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(Json(version(state, file.id).await?))
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct StreamOverride {
    /// New values; `null` returns the value from the analysis. Allowed fields: `language`, `title`,
    /// `is_forced`, `is_sdh`, `is_default`.
    #[schema(value_type = HashMap<String, serde_json::Value>)]
    #[serde(flatten)]
    pub fields: BTreeMap<String, Value>,
}

/// Manual track edit (language, title, forced, SDH, default). Re-analysis does not overwrite it.
#[utoipa::path(
    patch,
    path = "/admin/streams/{id}",
    tag = TAG,
    security(("bearer" = [])),
    params(("id" = Uuid, Path)),
    request_body = StreamOverride,
    responses((status = 200, body = VersionDto), (status = 404, body = Problem), (status = 422, body = Problem))
)]
pub async fn patch_stream(
    State(state): State<AppState>,
    Allowed(admin, _): Allowed<perm::LibraryEdit>,
    Path(id): Path<Uuid>,
    Json(req): Json<StreamOverride>,
) -> AppResult<Json<VersionDto>> {
    let (file_id, _) = db_files::stream_location(state.db(), id)
        .await?
        .ok_or(AppError::NotFound)?;
    let now = OffsetDateTime::now_utc();
    let mut tx = state.db().begin().await?;
    for (field, value) in &req.fields {
        if !OVERRIDABLE.contains(&field.as_str()) {
            return Err(AppError::field(field.clone(), "field cannot be edited"));
        }
        let valid = match field.as_str() {
            "language" => value.is_null() || value.as_str().and_then(lang::normalize).is_some(),
            "title" => value.is_null() || value.as_str().is_some_and(|t| t.chars().count() <= 256),
            _ => value.is_null() || value.is_boolean(),
        };
        if !valid {
            return Err(AppError::field(field.clone(), "invalid value"));
        }
        if value.is_null() {
            db_files::delete_override(&mut *tx, id, field).await?;
        } else {
            let value = match field.as_str() {
                "language" => json!(value.as_str().and_then(lang::normalize)),
                _ => value.clone(),
            };
            db_files::set_override(&mut *tx, id, field, &value, now).await?;
        }
    }
    tx.commit().await?;
    let file = load_file(&state, file_id).await?;
    analysis::recompute_summary(&state, file_id, file.summary.chapters_count).await?;
    state.events().publish(
        Some(admin.user_id),
        EventPayload::ItemUpdated {
            item_id: file.media_item_id,
        },
    );
    Ok(Json(version(&state, file_id).await?))
}

#[cfg(test)]
mod tests {
    use kinovna_extensions::files::FileEntry;

    use super::own_sidecars;

    fn entry(name: &str) -> FileEntry {
        FileEntry {
            name: name.into(),
            path: format!("Duna/{name}"),
            dir: false,
            size: None,
            modified: None,
            library: None,
        }
    }

    #[test]
    fn sidecars_of_the_deleted_video_only() {
        let entries: Vec<_> = [
            "Duna.mkv",
            "Duna-thumb.jpg",
            "Duna.nfo",
            "Duna.cs.srt",
            "Duna.2160p.mkv",
            "Duna.2160p-thumb.jpg",
            "Duna.2160p.nfo",
            "poster.jpg",
            "Dunaj.nfo",
        ]
        .iter()
        .map(|n| entry(n))
        .collect();
        assert_eq!(
            own_sidecars(&entries, "Duna.mkv"),
            ["Duna/Duna-thumb.jpg", "Duna/Duna.nfo", "Duna/Duna.cs.srt"]
        );
        assert_eq!(
            own_sidecars(&entries, "Duna.2160p.mkv"),
            ["Duna/Duna.2160p-thumb.jpg", "Duna/Duna.2160p.nfo"]
        );
    }
}
