//! Still frame from a video: the episode thumbnail when the metadata source has none (TMDB has no
//! stills for many episodes, especially new and local ones).

use std::process::Stdio;
use std::time::Duration;

use kinovna_extensions::source::FfmpegInput;
use tokio::process::Command;

use crate::tools::ToolError;

/// Max. width of the frame (thumbnails are scaled from it on demand).
pub const MAX_WIDTH: u32 = 1280;
/// Position when the duration is unknown.
const FALLBACK_AT_MS: i64 = 60_000;
/// A network source can be slow to seek.
const TIMEOUT: Duration = Duration::from_secs(120);

/// Frame position: 15 % into the video (past the cold open and the opening titles, as other
/// media servers do it).
pub fn position_ms(duration_ms: Option<i64>) -> i64 {
    match duration_ms {
        Some(d) if d > 0 => d * 15 / 100,
        _ => FALLBACK_AT_MS,
    }
}

/// ffmpeg arguments (without the program): one JPEG frame at `at_ms` to stdout.
pub fn still_args(input: &FfmpegInput, at_ms: i64) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-loglevel", "error"]
        .map(str::to_owned)
        .to_vec();
    a.extend(input.pre_input_args.iter().cloned());
    a.extend([
        "-ss".to_owned(),
        format!("{}.{:03}", at_ms / 1000, at_ms % 1000),
        "-i".to_owned(),
        input.input.clone(),
        "-map".to_owned(),
        "0:v:0".to_owned(),
        "-an".to_owned(),
        "-sn".to_owned(),
        "-dn".to_owned(),
        "-frames:v".to_owned(),
        "1".to_owned(),
        // square pixels (anamorphic DVDs), at most MAX_WIDTH wide, full range (the MJPEG encoder
        // refuses limited-range YUV)
        "-vf".to_owned(),
        format!(
            "scale=trunc(iw*sar/2)*2:ih,setsar=1,scale=min({MAX_WIDTH}\\,iw):-2:out_range=full,format=yuvj420p"
        ),
        "-c:v".to_owned(),
        "mjpeg".to_owned(),
        "-q:v".to_owned(),
        "3".to_owned(),
        "-f".to_owned(),
        "image2pipe".to_owned(),
        "pipe:1".to_owned(),
    ]);
    a
}

/// Grabs one frame as JPEG.
pub async fn grab_still(
    ffmpeg: &str,
    input: &FfmpegInput,
    at_ms: i64,
) -> Result<Vec<u8>, ToolError> {
    let output = Command::new(ffmpeg)
        .args(still_args(input, at_ms))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, output)
        .await
        .map_err(|_| ToolError::Timeout(ffmpeg.to_owned()))?
        .map_err(|e| ToolError::Spawn(ffmpeg.to_owned(), e))?;
    if !output.status.success() {
        tracing::debug!(stderr = %String::from_utf8_lossy(&output.stderr), "frame grab failed");
        return Err(ToolError::Failed(ffmpeg.to_owned(), output.status));
    }
    // a seek past the end gives no frame and still exits with 0
    if output.stdout.len() < 3 || output.stdout[..3] != [0xFF, 0xD8, 0xFF] {
        return Err(ToolError::InvalidOutput(ffmpeg.to_owned()));
    }
    Ok(output.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_args() {
        let input = FfmpegInput {
            input: "/media/a.mkv".into(),
            pre_input_args: Vec::new(),
            is_network: false,
        };
        let a = still_args(&input, 123_456).join(" ");
        assert!(a.contains("-ss 123.456 -i /media/a.mkv -map 0:v:0"));
        assert!(a.contains("-frames:v 1"));
        assert!(a.ends_with("-f image2pipe pipe:1"));
        assert_eq!(position_ms(Some(1_000_000)), 150_000);
        assert_eq!(position_ms(None), 60_000);
        assert_eq!(position_ms(Some(0)), 60_000);
    }

    /// Real ffmpeg (skipped where it is not installed): limited-range H.264 gives a JPEG.
    #[tokio::test]
    async fn grabs_jpeg_with_ffmpeg() {
        if crate::tools::version(crate::tools::ToolKind::Ffmpeg, "ffmpeg")
            .await
            .is_err()
        {
            return;
        }
        let input = FfmpegInput {
            input: concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../tests/media/h264_aac.mp4"
            )
            .into(),
            pre_input_args: Vec::new(),
            is_network: false,
        };
        let jpeg = grab_still("ffmpeg", &input, 500).await.unwrap();
        assert_eq!(jpeg[..3], [0xFF, 0xD8, 0xFF]);
        assert!(grab_still("ffmpeg", &input, 3_600_000).await.is_err());
    }
}
