//! Running external tools and detecting their version.

use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;

const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum ToolError {
    #[error("{0} could not be started: {1}")]
    Spawn(String, #[source] std::io::Error),
    #[error("{0} timed out")]
    Timeout(String),
    #[error("{0} exited with {1}")]
    Failed(String, std::process::ExitStatus),
    #[error("{0} returned unreadable output")]
    InvalidOutput(String),
}

/// The tool kind determines the switch for printing the version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    Ffmpeg,
    Ffprobe,
    MediaInfo,
}

impl ToolKind {
    fn version_arg(self) -> &'static str {
        match self {
            Self::Ffmpeg | Self::Ffprobe => "-version",
            Self::MediaInfo => "--Version",
        }
    }
}

/// Runs the tool with the version switch and returns its version.
pub async fn version(kind: ToolKind, program: &str) -> Result<String, ToolError> {
    let output = Command::new(program)
        .arg(kind.version_arg())
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(VERSION_TIMEOUT, output)
        .await
        .map_err(|_| ToolError::Timeout(program.to_owned()))?
        .map_err(|e| ToolError::Spawn(program.to_owned(), e))?;
    if !output.status.success() {
        return Err(ToolError::Failed(program.to_owned(), output.status));
    }
    Ok(parse_version(
        kind,
        &String::from_utf8_lossy(&output.stdout),
    ))
}

fn parse_version(kind: ToolKind, stdout: &str) -> String {
    let mut lines = stdout.lines().map(str::trim).filter(|l| !l.is_empty());
    match kind {
        // "ffmpeg version 8.0-essentials_build-www.gyan.dev Copyright (c) ..."
        ToolKind::Ffmpeg | ToolKind::Ffprobe => lines
            .next()
            .and_then(|l| l.split_whitespace().nth(2))
            .unwrap_or_default()
            .to_owned(),
        // "MediaInfo Command line,\nMediaInfoLib - v25.10"
        ToolKind::MediaInfo => lines
            .find_map(|l| l.strip_prefix("MediaInfoLib - v"))
            .unwrap_or_default()
            .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ffmpeg_version() {
        let out = "ffmpeg version 8.0-essentials_build-www.gyan.dev Copyright (c) 2000-2025\nbuilt with gcc";
        assert_eq!(
            parse_version(ToolKind::Ffmpeg, out),
            "8.0-essentials_build-www.gyan.dev"
        );
    }

    #[test]
    fn parses_mediainfo_version() {
        let out = "MediaInfo Command line, \r\nMediaInfoLib - v25.10\r\n";
        assert_eq!(parse_version(ToolKind::MediaInfo, out), "25.10");
    }

    #[test]
    fn unknown_output_gives_empty_version() {
        assert_eq!(parse_version(ToolKind::Ffprobe, ""), "");
    }
}
