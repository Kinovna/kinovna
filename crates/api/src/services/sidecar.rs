//! The `gen_audio` job (server specification 5.14): a compatible EAC3 sidecar from an audio track the
//! device cannot play. The engine then only copies the sidecar in HLS instead of transcoding.

use kinovna_db::files::{self as db_files, ExternalTrackRow};
use kinovna_db::jobs;
use kinovna_media::sidecar;
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::{AppError, AppResult};
use crate::services::playback::ffmpeg_input;
use crate::state::AppState;

pub const GEN_AUDIO: &str = "gen_audio";

pub fn payload(file_id: Uuid, stream_index: i32) -> serde_json::Value {
    json!({ "media_file_id": file_id, "stream_index": stream_index })
}

/// Enqueues generation (if not already waiting). Returns the new job ID, or `None`.
pub async fn enqueue(
    state: &AppState,
    file_id: Uuid,
    stream_index: i32,
) -> AppResult<Option<Uuid>> {
    let payload = payload(file_id, stream_index);
    if jobs::is_pending(state.db(), GEN_AUDIO, &payload).await? {
        return Ok(None);
    }
    let id = jobs::enqueue(state.db(), GEN_AUDIO, &payload, OffsetDateTime::now_utc()).await?;
    Ok(Some(id))
}

/// Generates the sidecar and stores it as an external audio track. An existing sidecar is left alone.
pub async fn generate(
    state: &AppState,
    file_id: Uuid,
    stream_index: i32,
    on_progress: impl Fn(f64),
) -> AppResult<()> {
    if db_files::generated_audio(state.db(), file_id, stream_index)
        .await?
        .is_some()
    {
        return Ok(());
    }
    let file = db_files::file(state.db(), file_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let stream = db_files::streams_of_files(state.db(), &[file_id])
        .await?
        .into_iter()
        .find(|s| s.stream_index == stream_index && s.kind == "audio")
        .ok_or_else(|| AppError::BadRequest(format!("no audio stream {stream_index}")))?;

    let rel = format!("audio/{}_{stream_index}.mka", file_id.simple());
    let path = state.config().data_dir.join(&rel);
    let part = path.with_extension("mka.part");
    tokio::fs::create_dir_all(path.parent().expect("audio dir"))
        .await
        .map_err(AppError::internal)?;
    let (input, _registration) = ffmpeg_input(state, &file, None).await?;
    let channels = sidecar::channels(stream.channels.map(i32::from));
    let args = sidecar::gen_audio_args(&input, stream_index, channels, &part);
    let result = sidecar::run(&state.tools().ffmpeg, args, file.duration_ms, on_progress).await;
    if let Err(err) = result {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(AppError::Unavailable(format!("gen_audio failed: {err}")));
    }
    tokio::fs::rename(&part, &path)
        .await
        .map_err(AppError::internal)?;

    let track = ExternalTrackRow {
        id: Uuid::now_v7(),
        media_file_id: file_id,
        kind: "audio".into(),
        source: "generated".into(),
        provider: None,
        root_id: None,
        path: rel,
        codec: sidecar::CODEC.into(),
        language: stream.language.clone(),
        title: stream.title.clone(),
        is_forced: false,
        derived_from_stream: Some(stream_index),
    };
    db_files::insert_external_track(state.db(), &track).await?;
    tracing::info!(file = %file_id, stream = stream_index, "compatible audio generated");
    Ok(())
}
