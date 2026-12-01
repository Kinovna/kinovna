//! Running ffprobe and MediaInfo on a file or URL (server specification 5.6).

use std::process::Stdio;
use std::time::Duration;

use kinovna_extensions::source::FfmpegInput;
use serde_json::Value;
use tokio::process::Command;

use crate::tools::ToolError;

async fn run_json(program: &str, args: &[String], timeout: Duration) -> Result<Value, ToolError> {
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(timeout, output)
        .await
        .map_err(|_| ToolError::Timeout(program.to_owned()))?
        .map_err(|e| ToolError::Spawn(program.to_owned(), e))?;
    if !output.status.success() {
        tracing::debug!(program, stderr = %String::from_utf8_lossy(&output.stderr), "tool failed");
        return Err(ToolError::Failed(program.to_owned(), output.status));
    }
    serde_json::from_slice(&output.stdout).map_err(|_| ToolError::InvalidOutput(program.to_owned()))
}

/// `ffprobe -v error -print_format json -show_format -show_streams -show_chapters`.
pub async fn ffprobe(
    program: &str,
    input: &FfmpegInput,
    timeout: Duration,
) -> Result<Value, ToolError> {
    let mut args: Vec<String> = [
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-show_chapters",
    ]
    .map(str::to_owned)
    .to_vec();
    args.extend(input.pre_input_args.iter().cloned());
    args.push("-i".into());
    args.push(input.input.clone());
    run_json(program, &args, timeout).await
}

/// `mediainfo --Output=JSON --Full`. MediaInfo cannot use custom HTTP headers, so sources
/// with headers or a transform are served to it through the internal source endpoint.
pub async fn mediainfo(program: &str, input: &str, timeout: Duration) -> Result<Value, ToolError> {
    let args = [
        "--Output=JSON".to_owned(),
        "--Full".to_owned(),
        input.to_owned(),
    ];
    let value = run_json(program, &args, timeout).await?;
    // MediaInfo reports unreadable input as a success without tracks.
    let has_tracks = value
        .get("media")
        .and_then(|m| m.get("track"))
        .and_then(Value::as_array)
        .is_some_and(|t| t.len() > 1);
    if has_tracks {
        Ok(value)
    } else {
        Err(ToolError::InvalidOutput(program.to_owned()))
    }
}
