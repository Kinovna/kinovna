//! Subtitles for clients (server specification 5.13): signed URLs `/subtitles/{track_ref}.{vtt|ass}`,
//! conversion by ffmpeg with a cache in `data_dir/cache/subs/` and subtitles from extensions (`SubtitleProvider`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use futures_util::future::join_all;
use kinovna_db::files::{self as db_files, ExternalTrackRow, FileRow};
use kinovna_db::roots::{self, RootRow};
use kinovna_domain::paths::{resolve_in_root, to_rel_path};
use kinovna_domain::playback::{SubtitleDelivery, SubtitleOut, SubtitleRef, subtitle_format};
use kinovna_extensions::subtitle::{SubtitleCandidate, SubtitleFile};
use kinovna_extensions::types::{FileRef, ItemRef, Lang};
use kinovna_extensions::{DEFAULT_CALL_TIMEOUT, with_timeout};
use kinovna_media::subtitles::{self, SubtitleInput, SubtitleOutput, decode_text, text_demuxer};
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::playback::{ffmpeg_input, signed};
use crate::state::AppState;

/// Max. subtitle file size (downloaded and read from the library).
pub const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Subtitle track from `track_ref` (`emb_{file}_{index}` or `ext_{id}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackRef {
    Embedded { file_id: Uuid, index: i32 },
    External(Uuid),
}

impl TrackRef {
    pub fn new(file_id: Uuid, r: SubtitleRef) -> Self {
        match r {
            SubtitleRef::Embedded(index) => Self::Embedded { file_id, index },
            SubtitleRef::External(id) => Self::External(id),
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        if let Some(id) = value.strip_prefix("ext_") {
            return Uuid::parse_str(id).ok().map(Self::External);
        }
        let (file, index) = value.strip_prefix("emb_")?.rsplit_once('_')?;
        Some(Self::Embedded {
            file_id: Uuid::parse_str(file).ok()?,
            index: index.parse().ok()?,
        })
    }

    pub fn subtitle_ref(self) -> SubtitleRef {
        match self {
            Self::Embedded { index, .. } => SubtitleRef::Embedded(index),
            Self::External(id) => SubtitleRef::External(id),
        }
    }
}

impl std::fmt::Display for TrackRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Embedded { file_id, index } => write!(f, "emb_{}_{index}", file_id.simple()),
            Self::External(id) => write!(f, "ext_{}", id.simple()),
        }
    }
}

pub fn path(track: TrackRef, output: SubtitleOutput) -> String {
    format!(
        "{}/subtitles/{track}.{}",
        crate::API_PREFIX,
        output.extension()
    )
}

/// Signed subtitle URL that the client receives as an external file (otherwise `None`).
pub fn url(state: &AppState, file_id: Uuid, s: &SubtitleOut, user_id: Uuid) -> Option<String> {
    if s.delivery != SubtitleDelivery::External || !s.available {
        return None;
    }
    let output = if s.format == "ass" {
        SubtitleOutput::Ass
    } else {
        SubtitleOutput::WebVtt
    };
    let track = TrackRef::new(file_id, s.track);
    Some(signed(state, &path(track, output), user_id))
}

// ---------- conversion with cache ----------

/// Locks by cache path: only one ffmpeg converts the same track at a time.
fn lock_for(key: &Path) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .expect("subtitle locks");
    // locks that nobody holds are released over time
    locks.retain(|_, l| Arc::strong_count(l) > 1);
    Arc::clone(locks.entry(key.to_owned()).or_default())
}

pub fn cache_dir(state: &AppState) -> PathBuf {
    state.config().data_dir.join("cache").join("subs")
}

/// Subtitles in the output format (from the cache, otherwise converted and stored).
pub async fn render(
    state: &AppState,
    track: TrackRef,
    output: SubtitleOutput,
) -> AppResult<String> {
    let source = Source::load(state, track).await?;
    let file = cache_dir(state).join(format!("{track}_{}.{}", source.version, output.extension()));
    let lock = lock_for(&file);
    let _guard = lock.lock().await;
    if let Ok(text) = tokio::fs::read_to_string(&file).await {
        return Ok(text);
    }
    let ffmpeg = state.tools().ffmpeg;
    let text = match &source.kind {
        SourceKind::Embedded { file, index } => {
            let (input, _registration) = ffmpeg_input(state, file, None).await?;
            subtitles::convert(
                &ffmpeg,
                SubtitleInput::Stream {
                    input: &input,
                    index: *index,
                },
                output,
            )
            .await
        }
        SourceKind::Text { text, format } => {
            subtitles::convert(&ffmpeg, SubtitleInput::Text { text, format }, output).await
        }
    }
    .map_err(|e| AppError::Unavailable(format!("subtitle conversion failed: {e}")))?;
    write_atomic(&file, text.as_bytes()).await?;
    Ok(text)
}

/// Text subtitles (convertible to WebVTT/ASS), not pictures like PGS or VobSub.
pub fn is_text_codec(codec: &str) -> bool {
    text_demuxer(subtitle_format(codec)).is_some()
}

/// Text of a subtitle track for extensions (`host.files.subtitle_text`): ASS/SSA tracks as ASS
/// (styles stay), others as WebVTT. Returns the format (`ass`, `vtt`) and the text.
pub async fn track_text(state: &AppState, track: TrackRef) -> AppResult<(&'static str, String)> {
    let codec = match track {
        TrackRef::Embedded { file_id, index } => db_files::streams_of_files(state.db(), &[file_id])
            .await?
            .into_iter()
            .find(|s| s.stream_index == index && s.kind == "subtitle")
            .map(|s| s.codec),
        TrackRef::External(id) => db_files::external_track(state.db(), id)
            .await?
            .filter(|t| t.kind == "subtitle")
            .map(|t| t.codec),
    }
    .ok_or(AppError::NotFound)?;
    let output = if matches!(subtitle_format(&codec), "ass" | "ssa") {
        SubtitleOutput::Ass
    } else {
        SubtitleOutput::WebVtt
    };
    let text = render(state, track, output).await?;
    Ok((output.extension(), text))
}

async fn write_atomic(path: &Path, bytes: &[u8]) -> AppResult<()> {
    tokio::fs::create_dir_all(path.parent().expect("cache parent"))
        .await
        .map_err(AppError::internal)?;
    let part = path.with_extension("part");
    tokio::fs::write(&part, bytes)
        .await
        .map_err(AppError::internal)?;
    tokio::fs::rename(&part, path)
        .await
        .map_err(AppError::internal)
}

enum SourceKind {
    Embedded { file: Box<FileRow>, index: i32 },
    Text { text: String, format: String },
}

struct Source {
    kind: SourceKind,
    /// Source version in the cache file name (a file change = a new conversion).
    version: i64,
}

impl Source {
    async fn load(state: &AppState, track: TrackRef) -> AppResult<Self> {
        match track {
            TrackRef::Embedded { file_id, index } => {
                let file = db_files::file(state.db(), file_id)
                    .await?
                    .ok_or(AppError::NotFound)?;
                let stream = db_files::streams_of_files(state.db(), &[file_id])
                    .await?
                    .into_iter()
                    .find(|s| s.stream_index == index && s.kind == "subtitle")
                    .ok_or(AppError::NotFound)?;
                if text_demuxer(subtitle_format(&stream.codec)).is_none() {
                    return Err(AppError::BadRequest(format!(
                        "image subtitles ({}) cannot be converted",
                        stream.codec
                    )));
                }
                let version = file.mtime.map_or(0, |m| m.unix_timestamp());
                Ok(Self {
                    kind: SourceKind::Embedded {
                        file: Box::new(file),
                        index,
                    },
                    version,
                })
            }
            TrackRef::External(id) => {
                let track = db_files::external_track(state.db(), id)
                    .await?
                    .filter(|t| t.kind == "subtitle")
                    .ok_or(AppError::NotFound)?;
                let format = subtitle_format(&track.codec).to_owned();
                if text_demuxer(&format).is_none() {
                    return Err(AppError::BadRequest(format!(
                        "image subtitles ({}) cannot be converted",
                        track.codec
                    )));
                }
                let path = external_path(state, &track).await?;
                let meta = tokio::fs::metadata(&path)
                    .await
                    .map_err(|_| AppError::NotFound)?;
                if meta.len() > MAX_BYTES {
                    return Err(AppError::BadRequest("subtitle file is too large".into()));
                }
                let version = meta
                    .modified()
                    .ok()
                    .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64);
                let bytes = tokio::fs::read(&path).await.map_err(AppError::internal)?;
                // CP1250 / ISO-8859-2 from the library is converted to UTF-8
                let (text, _) = decode_text(&bytes);
                Ok(Self {
                    kind: SourceKind::Text { text, format },
                    version,
                })
            }
        }
    }
}

/// Path to the external track file: in the library root, otherwise in `data_dir`.
pub async fn external_path(state: &AppState, track: &ExternalTrackRow) -> AppResult<PathBuf> {
    match track.root_id {
        Some(root_id) => {
            let root = roots::get(state.db(), root_id)
                .await?
                .ok_or(AppError::NotFound)?;
            resolve_in_root(Path::new(&root.mount_path), &track.path)
                .map_err(|_| AppError::NotFound)
        }
        None => Ok(state.config().data_dir.join(&track.path)),
    }
}

/// Text subtitles in UTF-8, others unchanged.
fn normalized(codec: &str, bytes: &[u8]) -> Vec<u8> {
    if text_demuxer(subtitle_format(codec)).is_some() {
        decode_text(bytes).0.into_bytes()
    } else {
        bytes.to_vec()
    }
}

/// Saves downloaded subtitles to `data_dir/subs/` (text ones in UTF-8). Returns the relative path.
pub async fn store(
    state: &AppState,
    extension: &str,
    codec: &str,
    bytes: &[u8],
) -> AppResult<String> {
    let rel = format!("subs/{}.{extension}", Uuid::now_v7());
    write_atomic(
        &state.config().data_dir.join(&rel),
        &normalized(codec, bytes),
    )
    .await?;
    Ok(rel)
}

/// Folder and base name of the video in a writable root (`None` = the video is not in the library,
/// the root is read-only or not mounted).
async fn sidecar_target(
    state: &AppState,
    file: &FileRow,
) -> AppResult<Option<(RootRow, PathBuf, String)>> {
    let (Some(root_id), Some(rel_path)) = (file.root_id, file.rel_path.as_deref()) else {
        return Ok(None);
    };
    let Some(root) = roots::get(state.db(), root_id).await? else {
        return Ok(None);
    };
    if !root.writable || !root.active || !Path::new(&root.mount_path).is_dir() {
        return Ok(None);
    }
    let Ok(video) = resolve_in_root(Path::new(&root.mount_path), rel_path) else {
        return Ok(None);
    };
    let (Some(dir), Some(stem)) = (
        video.parent().map(Path::to_path_buf),
        video
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_owned),
    ) else {
        return Ok(None);
    };
    Ok(Some((root, dir, stem)))
}

/// Subtitle name next to the video as in Jellyfin: `Video.cze.srt`, `Video.cze.forced.srt`;
/// others with the same language `Video.cze.2.srt`.
fn sidecar_name(
    stem: &str,
    language: Option<&str>,
    forced: bool,
    extension: &str,
    n: u32,
) -> String {
    let mut name = stem.to_owned();
    if let Some(lang) = language {
        name.push('.');
        name.push_str(lang);
    }
    if forced {
        name.push_str(".forced");
    }
    if n > 1 {
        name.push_str(&format!(".{n}"));
    }
    format!("{name}.{extension}")
}

/// Subtitles to write next to the video.
struct Sidecar<'a> {
    language: Option<&'a str>,
    forced: bool,
    extension: &'a str,
    data: &'a [u8],
}

/// Writes subtitles next to the video under a free name (overwrites nothing). Returns the relative path in the root.
async fn write_sidecar(
    root: &RootRow,
    dir: &Path,
    stem: &str,
    sub: Sidecar<'_>,
) -> AppResult<String> {
    use tokio::io::AsyncWriteExt;
    for n in 1..100 {
        let path = dir.join(sidecar_name(
            stem,
            sub.language,
            sub.forced,
            sub.extension,
            n,
        ));
        let mut out = match tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .await
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(AppError::internal(e)),
        };
        let written = match out.write_all(sub.data).await {
            Ok(()) => out.flush().await,
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(AppError::internal(e));
        }
        let canonical_root = Path::new(&root.mount_path)
            .canonicalize()
            .map_err(AppError::internal)?;
        let canonical = path.canonicalize().map_err(AppError::internal)?;
        return to_rel_path(&canonical_root, &canonical).ok_or_else(|| {
            AppError::BadRequest("subtitle path is outside the storage root".into())
        });
    }
    Err(AppError::Conflict(
        "too many subtitle files with this name".into(),
    ))
}

/// Deletes a track file created by the server (downloaded and uploaded subtitles – also next to the video –
/// and generated audio). Files from the library stay.
pub async fn remove_owned_file(state: &AppState, track: &ExternalTrackRow) {
    if track.source == "library" {
        return;
    }
    let Ok(path) = external_path(state, track).await else {
        return;
    };
    if let Err(err) = tokio::fs::remove_file(&path).await
        && err.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(path = %path.display(), error = %err, "cannot remove track file");
    }
}

/// Moves subtitles previously stored in `data_dir` next to the video (named as in Jellyfin), so that
/// Files, Jellyfin and muxing see them. Videos outside writable roots stay unchanged.
pub async fn relocate_server_subtitles(state: &AppState) -> AppResult<usize> {
    let mut moved = 0;
    for track in db_files::server_subtitle_tracks(state.db()).await? {
        let Some(file) = db_files::file(state.db(), track.media_file_id).await? else {
            continue;
        };
        let Some((root, dir, stem)) = sidecar_target(state, &file).await? else {
            continue;
        };
        let old = state.config().data_dir.join(&track.path);
        let Ok(data) = tokio::fs::read(&old).await else {
            continue;
        };
        let extension = Path::new(&track.path)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("srt")
            .to_owned();
        let sub = Sidecar {
            language: track.language.as_deref(),
            forced: track.is_forced,
            extension: &extension,
            data: &data,
        };
        let rel = write_sidecar(&root, &dir, &stem, sub).await?;
        db_files::set_external_track_location(state.db(), track.id, Some(root.id), &rel).await?;
        let _ = tokio::fs::remove_file(&old).await;
        moved += 1;
    }
    if moved > 0 {
        tracing::info!(moved, "subtitles moved next to their videos");
    }
    Ok(moved)
}

// ---------- subtitles from extensions ----------

/// Extension and codec for a subtitle format from extensions.
pub fn codec_for_format(format: &str) -> Option<(&'static str, &'static str)> {
    match format.to_ascii_lowercase().as_str() {
        "srt" | "subrip" => Some(("srt", "subrip")),
        "ass" | "ssa" => Some(("ass", "ass")),
        "vtt" | "webvtt" => Some(("vtt", "webvtt")),
        _ => None,
    }
}

pub fn file_ref(file: &FileRow) -> FileRef {
    let name = file
        .rel_path
        .as_deref()
        .or(file.url.as_deref())
        .and_then(|p| p.split(['?', '#']).next())
        .and_then(|p| p.rsplit(['/', '\\']).next())
        .filter(|n| !n.is_empty())
        .map(str::to_owned);
    FileRef {
        id: file.id,
        item_id: file.media_item_id,
        file_name: name,
        size: file.size.map(|s| s.max(0) as u64),
        duration_ms: file.duration_ms.map(|d| d.max(0) as u64),
    }
}

/// Search across all extensions at once; an unavailable extension is just missing from the result.
pub async fn search(
    state: &AppState,
    item: &ItemRef,
    file: &FileRow,
    langs: &[Lang],
) -> Vec<SubtitleCandidate> {
    let file = file_ref(file);
    let providers = state.extensions().subtitle_providers();
    let results = join_all(providers.iter().map(|p| {
        let file = &file;
        async move {
            let res = with_timeout(DEFAULT_CALL_TIMEOUT, p.search(item, file, langs)).await;
            (p.id().to_owned(), res)
        }
    }))
    .await;
    let mut out = Vec::new();
    for (provider, res) in results {
        match res {
            Ok(list) => out.extend(list.into_iter().map(|mut c| {
                c.provider = provider.clone();
                c
            })),
            Err(err) => tracing::warn!(%provider, error = %err, "subtitle search failed"),
        }
    }
    // match with the release first
    out.sort_by_key(|c| !c.release_match);
    out
}

/// Downloads subtitles from an extension and stores them as an external track of the file.
pub async fn download(
    state: &AppState,
    file: &FileRow,
    candidate: &SubtitleCandidate,
) -> AppResult<ExternalTrackRow> {
    let provider = state
        .extensions()
        .subtitle_providers()
        .into_iter()
        .find(|p| p.id() == candidate.provider)
        .ok_or(AppError::NotFound)?;
    let SubtitleFile {
        file_name,
        format,
        lang,
        data,
    } = with_timeout(DEFAULT_CALL_TIMEOUT, provider.download(candidate))
        .await
        .map_err(|e| AppError::Unavailable(e.to_string()))?;
    if data.len() as u64 > MAX_BYTES {
        return Err(AppError::BadRequest("subtitle file is too large".into()));
    }
    let (extension, codec) = codec_for_format(&format)
        .ok_or_else(|| AppError::BadRequest(format!("unsupported subtitle format {format}")))?;
    let title = Some(file_name).filter(|n| !n.is_empty());
    save(
        state,
        file,
        NewSubtitle {
            source: "provider",
            provider: Some(provider.id()),
            extension,
            codec,
            language: Some(lang.as_str()),
            title: title.as_deref(),
            is_forced: candidate.is_forced,
            data: &data,
        },
    )
    .await
}

/// Subtitles that the server stores itself (from an extension or uploaded).
pub struct NewSubtitle<'a> {
    /// `provider` or `upload`.
    pub source: &'a str,
    pub provider: Option<&'a str>,
    pub extension: &'a str,
    pub codec: &'a str,
    /// Without a language (or with an unknown code) it is detected from the text.
    pub language: Option<&'a str>,
    pub title: Option<&'a str>,
    pub is_forced: bool,
    pub data: &'a [u8],
}

/// Saves subtitles (in UTF-8) and adds them as an external track of the file: next to the video named
/// as in Jellyfin (`Video.cze.srt`), for videos outside a writable root into `data_dir/subs/`.
pub async fn save(
    state: &AppState,
    file: &FileRow,
    new: NewSubtitle<'_>,
) -> AppResult<ExternalTrackRow> {
    let language = new
        .language
        .and_then(kinovna_media::analysis::lang::normalize)
        .or_else(|| subtitles::guess_language(&decode_text(new.data).0).map(str::to_owned));
    let (root_id, rel) = match sidecar_target(state, file).await? {
        Some((root, dir, stem)) => {
            let data = normalized(new.codec, new.data);
            let sub = Sidecar {
                language: language.as_deref(),
                forced: new.is_forced,
                extension: new.extension,
                data: &data,
            };
            (Some(root.id), write_sidecar(&root, &dir, &stem, sub).await?)
        }
        None => (
            None,
            store(state, new.extension, new.codec, new.data).await?,
        ),
    };
    let track = ExternalTrackRow {
        id: Uuid::now_v7(),
        media_file_id: file.id,
        kind: "subtitle".into(),
        source: new.source.into(),
        provider: new.provider.map(str::to_owned),
        root_id,
        path: rel,
        codec: new.codec.into(),
        language,
        title: new.title.map(str::to_owned),
        is_forced: new.is_forced,
        derived_from_stream: None,
    };
    if let Err(err) = db_files::insert_external_track(state.db(), &track).await {
        remove_owned_file(state, &track).await;
        return Err(err.into());
    }
    Ok(track)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecars_are_named_like_jellyfin() {
        assert_eq!(
            sidecar_name("Duna.2021", Some("cze"), false, "srt", 1),
            "Duna.2021.cze.srt"
        );
        assert_eq!(
            sidecar_name("Duna.2021", Some("eng"), true, "ass", 1),
            "Duna.2021.eng.forced.ass"
        );
        assert_eq!(
            sidecar_name("Duna.2021", Some("cze"), false, "srt", 2),
            "Duna.2021.cze.2.srt"
        );
        assert_eq!(
            sidecar_name("Duna.2021", None, false, "srt", 1),
            "Duna.2021.srt"
        );
    }

    #[test]
    fn track_refs_round_trip() {
        let file = Uuid::now_v7();
        for r in [
            TrackRef::Embedded {
                file_id: file,
                index: 3,
            },
            TrackRef::External(Uuid::now_v7()),
        ] {
            assert_eq!(TrackRef::parse(&r.to_string()), Some(r));
        }
        assert_eq!(TrackRef::parse("emb_x_1"), None);
        assert_eq!(TrackRef::parse("ext_nope"), None);
    }
}
