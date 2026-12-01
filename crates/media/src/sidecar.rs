//! Compatible audio sidecar (`gen_audio`, server specification 5.14): an audio track the device
//! cannot play (DTS, TrueHD, ...) is converted once to EAC3 and HLS then only copies it instead of
//! transcoding on every playback.

use std::path::Path;
use std::process::Stdio;

use kinovna_extensions::source::FfmpegInput;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;

use crate::tools::ToolError;

pub const CODEC: &str = "eac3";
pub const BITRATE_KBPS: i32 = 640;
/// At most 5.1 (EAC3 in HLS).
pub const MAX_CHANNELS: i32 = 6;
const STDERR_TAIL: usize = 2000;

/// Number of sidecar channels for a source with `source` channels.
pub fn channels(source: Option<i32>) -> i32 {
    source.unwrap_or(MAX_CHANNELS).clamp(1, MAX_CHANNELS)
}

/// ffmpeg arguments (without the program): track `stream` → EAC3 in Matroska to `output`,
/// progress to stdout (`-progress`).
pub fn gen_audio_args(
    input: &FfmpegInput,
    stream: i32,
    channels: i32,
    output: &Path,
) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-loglevel", "error", "-y"]
        .map(str::to_owned)
        .to_vec();
    a.extend(input.pre_input_args.iter().cloned());
    a.extend([
        "-i".to_owned(),
        input.input.clone(),
        "-map".to_owned(),
        format!("0:{stream}"),
        "-vn".to_owned(),
        "-sn".to_owned(),
        "-dn".to_owned(),
        "-c:a".to_owned(),
        CODEC.to_owned(),
        "-b:a".to_owned(),
        format!("{BITRATE_KBPS}k"),
        "-ac".to_owned(),
        channels.to_string(),
        "-progress".to_owned(),
        "pipe:1".to_owned(),
        "-nostats".to_owned(),
        "-f".to_owned(),
        "matroska".to_owned(),
        output.to_string_lossy().into_owned(),
    ]);
    a
}

/// Position from a `-progress` line (`out_time_us=` and the historical `out_time_ms=` are both in microseconds).
pub fn progress_ms(line: &str) -> Option<i64> {
    let value = line
        .strip_prefix("out_time_us=")
        .or_else(|| line.strip_prefix("out_time_ms="))?;
    value.trim().parse::<i64>().ok().map(|us| us / 1000)
}

/// Runs ffmpeg and continuously reports the share of work done (0–1) by media duration.
pub async fn run(
    ffmpeg: &str,
    args: Vec<String>,
    duration_ms: Option<i64>,
    on_progress: impl Fn(f64),
) -> Result<(), ToolError> {
    let mut child = Command::new(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| ToolError::Spawn(ffmpeg.to_owned(), e))?;
    let mut stderr = child.stderr.take().expect("piped stderr");
    let errors = tokio::spawn(async move {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf).await;
        buf
    });
    let mut lines = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
    let duration = duration_ms.filter(|d| *d > 0);
    while let Ok(Some(line)) = lines.next_line().await {
        if let (Some(ms), Some(total)) = (progress_ms(&line), duration) {
            on_progress((ms as f64 / total as f64).clamp(0.0, 1.0));
        }
    }
    let status = child
        .wait()
        .await
        .map_err(|e| ToolError::Spawn(ffmpeg.to_owned(), e))?;
    if !status.success() {
        let err = errors.await.unwrap_or_default();
        let err = String::from_utf8_lossy(&err);
        let tail = &err[err.len().saturating_sub(STDERR_TAIL)..];
        tracing::warn!(%status, stderr = %tail, "gen_audio failed");
        return Err(ToolError::Failed(ffmpeg.to_owned(), status));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_args_and_parses_progress() {
        let input = FfmpegInput {
            input: "/media/a.mkv".into(),
            pre_input_args: Vec::new(),
            is_network: false,
        };
        let a = gen_audio_args(&input, 2, channels(Some(8)), Path::new("out.mka.part")).join(" ");
        assert!(a.contains("-i /media/a.mkv -map 0:2 -vn -sn -dn -c:a eac3 -b:a 640k -ac 6"));
        assert!(a.ends_with("-f matroska out.mka.part"));
        assert_eq!(channels(Some(2)), 2);
        assert_eq!(progress_ms("out_time_us=1500000"), Some(1500));
        assert_eq!(progress_ms("out_time_ms=2000000"), Some(2000));
        assert_eq!(progress_ms("out_time_us=N/A"), None);
        assert_eq!(progress_ms("frame=1"), None);
    }
}
