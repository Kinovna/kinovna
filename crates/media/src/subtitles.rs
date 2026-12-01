//! Subtitles for clients (server specification 5.13): detecting the encoding of text subtitles
//! (UTF-8/UTF-16 with BOM, CP1250, ISO-8859-2) and conversion by ffmpeg to WebVTT or ASS.

use std::process::Stdio;
use std::time::Duration;

use encoding_rs::{Encoding, ISO_8859_2, UTF_8, WINDOWS_1250};
use kinovna_extensions::source::FfmpegInput;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::tools::ToolError;

/// Extracting an embedded track reads the whole file (can take a while for a network source).
const STREAM_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const TEXT_TIMEOUT: Duration = Duration::from_secs(60);
/// How much of the ffmpeg stderr tail to log on error.
const STDERR_TAIL: usize = 2000;

/// Output format for the client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleOutput {
    WebVtt,
    Ass,
}

impl SubtitleOutput {
    /// From the URL extension (`vtt`, `ass`).
    pub fn from_extension(ext: &str) -> Option<Self> {
        match ext {
            "vtt" => Some(Self::WebVtt),
            "ass" => Some(Self::Ass),
            _ => None,
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::WebVtt => "vtt",
            Self::Ass => "ass",
        }
    }

    pub fn content_type(self) -> &'static str {
        match self {
            Self::WebVtt => "text/vtt; charset=utf-8",
            Self::Ass => "text/x-ssa; charset=utf-8",
        }
    }

    fn muxer(self) -> &'static str {
        match self {
            Self::WebVtt => "webvtt",
            Self::Ass => "ass",
        }
    }

    /// Normalized source format (`subtitle_format`) that is returned unchanged.
    fn same_as(self, format: &str) -> bool {
        matches!(
            (self, format),
            (Self::WebVtt, "webvtt") | (Self::Ass, "ass")
        )
    }
}

/// ffmpeg demuxer for a text subtitle format (`None` = image-based or unknown).
pub fn text_demuxer(format: &str) -> Option<&'static str> {
    match format {
        "srt" => Some("srt"),
        "ass" => Some("ass"),
        "webvtt" => Some("webvtt"),
        _ => None,
    }
}

/// Subtitle text encoding. Czech and Slovak subtitles are often in CP1250 or ISO-8859-2;
/// they differ mainly in the letters š, ž, ť (CP1250 has them in the range 0x80–0x9F, where ISO-8859-2
/// has only control characters).
pub fn detect_encoding(bytes: &[u8]) -> &'static Encoding {
    if let Some((encoding, _)) = Encoding::for_bom(bytes) {
        return encoding;
    }
    if std::str::from_utf8(bytes).is_ok() {
        return UTF_8;
    }
    if bytes.iter().any(|b| (0x80..=0x9F).contains(b)) {
        return WINDOWS_1250;
    }
    // Š Ť Ž š ť in ISO-8859-2 (in CP1250 ©«®ą»)
    if bytes
        .iter()
        .any(|b| matches!(b, 0xA9 | 0xAB | 0xAE | 0xB9 | 0xBB))
    {
        return ISO_8859_2;
    }
    WINDOWS_1250
}

/// Subtitle text in UTF-8 (without BOM) and the name of the original encoding.
pub fn decode_text(bytes: &[u8]) -> (String, &'static str) {
    let encoding = detect_encoding(bytes);
    let (text, _) = encoding.decode_with_bom_removal(bytes);
    (text.into_owned(), encoding.name())
}

/// Subtitle language by text (ISO 639-2), when the file name does not have it: Czech and Slovak
/// by letters that only one of them has, English by common words.
pub fn guess_language(text: &str) -> Option<&'static str> {
    let (mut cze, mut slo, mut letters) = (0usize, 0usize, 0usize);
    for c in text.chars() {
        match c {
            'ě' | 'ř' | 'ů' | 'Ě' | 'Ř' | 'Ů' => cze += 1,
            'ľ' | 'ĺ' | 'ŕ' | 'ô' | 'ä' | 'Ľ' | 'Ĺ' | 'Ŕ' | 'Ô' | 'Ä' => slo += 1,
            _ => {}
        }
        if c.is_alphabetic() {
            letters += 1;
        }
    }
    // at least a few occurrences per thousand letters, so a single name does not decide
    let enough = |n: usize| n >= 5 && n * 1000 >= letters;
    if enough(cze) && cze > slo * 2 {
        return Some("cze");
    }
    if enough(slo) && slo > cze * 2 {
        return Some("slo");
    }
    let words: Vec<String> = text
        .split(|c: char| !c.is_alphabetic() && c != '\'')
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let common = words
        .iter()
        .filter(|w| {
            matches!(
                w.as_str(),
                "the" | "you" | "and" | "what" | "is" | "it" | "i'm" | "don't"
            )
        })
        .count();
    (words.len() >= 50 && common * 20 >= words.len()).then_some("eng")
}

/// Where the subtitles are read from.
pub enum SubtitleInput<'a> {
    /// Embedded track of the file (`stream_index`).
    Stream { input: &'a FfmpegInput, index: i32 },
    /// External subtitle text (already in UTF-8) in `srt`, `ass` or `webvtt` format.
    Text { text: &'a str, format: &'a str },
}

/// ffmpeg arguments (without the program); the result goes to stdout, the text to stdin.
pub fn convert_args(input: &SubtitleInput<'_>, output: SubtitleOutput) -> Vec<String> {
    let mut a: Vec<String> = ["-hide_banner", "-nostdin", "-loglevel", "error"]
        .map(str::to_owned)
        .to_vec();
    match input {
        SubtitleInput::Stream { input, index } => {
            // `-nostdin` would close the input for the text; for a stream we do not need stdin
            a.extend(input.pre_input_args.iter().cloned());
            a.extend([
                "-i".to_owned(),
                input.input.clone(),
                "-map".to_owned(),
                format!("0:{index}"),
            ]);
        }
        SubtitleInput::Text { format, .. } => {
            a.retain(|x| x != "-nostdin");
            a.extend([
                "-f".to_owned(),
                text_demuxer(format).unwrap_or(format).to_owned(),
                "-i".to_owned(),
                "pipe:0".to_owned(),
            ]);
        }
    }
    a.extend([
        "-vn".to_owned(),
        "-an".to_owned(),
        "-dn".to_owned(),
        "-c:s".to_owned(),
        output.muxer().to_owned(),
        "-f".to_owned(),
        output.muxer().to_owned(),
        "pipe:1".to_owned(),
    ]);
    a
}

/// Converts subtitles to the output format. Text that is already in the format is returned unchanged.
pub async fn convert(
    ffmpeg: &str,
    input: SubtitleInput<'_>,
    output: SubtitleOutput,
) -> Result<String, ToolError> {
    if let SubtitleInput::Text { text, format } = &input
        && output.same_as(format)
    {
        return Ok((*text).to_owned());
    }
    let (stdin_text, timeout) = match &input {
        SubtitleInput::Text { text, .. } => (Some((*text).to_owned()), TEXT_TIMEOUT),
        SubtitleInput::Stream { .. } => (None, STREAM_TIMEOUT),
    };
    let mut child = Command::new(ffmpeg)
        .args(convert_args(&input, output))
        .stdin(if stdin_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| ToolError::Spawn(ffmpeg.to_owned(), e))?;
    if let (Some(text), Some(mut stdin)) = (stdin_text, child.stdin.take()) {
        tokio::spawn(async move {
            let _ = stdin.write_all(text.as_bytes()).await;
            let _ = stdin.shutdown().await;
        });
    }
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let work = async {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let (r1, r2) = tokio::join!(stdout.read_to_end(&mut out), stderr.read_to_end(&mut err));
        r1.and(r2)
            .map_err(|e| ToolError::Spawn(ffmpeg.to_owned(), e))?;
        let status = child
            .wait()
            .await
            .map_err(|e| ToolError::Spawn(ffmpeg.to_owned(), e))?;
        Ok::<_, ToolError>((status, out, err))
    };
    let (status, out, err) = tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| ToolError::Timeout(ffmpeg.to_owned()))??;
    if !status.success() {
        let err = String::from_utf8_lossy(&err);
        let tail = &err[err.len().saturating_sub(STDERR_TAIL)..];
        tracing::warn!(%status, stderr = %tail, "subtitle conversion failed");
        return Err(ToolError::Failed(ffmpeg.to_owned(), status));
    }
    String::from_utf8(out).map_err(|_| ToolError::InvalidOutput(ffmpeg.to_owned()))
}

/// Shifts subtitle times back by `offset_ms` (the HLS stream starts at `stream_offset_ms`, the player
/// counts time from the stream start). Subtitles that end before the start drop out; the start
/// is clipped to 0. WebVTT: `start --> end` lines, ASS: `Dialogue:` lines.
pub fn shift(text: &str, output: SubtitleOutput, offset_ms: i64) -> String {
    if offset_ms == 0 {
        return text.to_owned();
    }
    match output {
        SubtitleOutput::WebVtt => shift_vtt(text, offset_ms),
        SubtitleOutput::Ass => shift_ass(text, offset_ms),
    }
}

fn shift_vtt(text: &str, offset_ms: i64) -> String {
    let normalized = text.replace("\r\n", "\n");
    let mut out = Vec::new();
    for block in normalized.split("\n\n") {
        let mut lines: Vec<String> = block.lines().map(str::to_owned).collect();
        if let Some(i) = lines.iter().position(|l| l.contains("-->")) {
            let (start, rest) = lines[i].split_once("-->").unwrap_or((&lines[i], ""));
            let rest = rest.trim_start();
            let (end, settings) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            if let (Some(s), Some(e)) = (vtt_time(start.trim()), vtt_time(end)) {
                let (s, e) = (s - offset_ms, e - offset_ms);
                if e <= 0 {
                    continue;
                }
                let settings = if settings.is_empty() {
                    String::new()
                } else {
                    format!(" {settings}")
                };
                lines[i] = format!("{} --> {}{settings}", vtt_format(s.max(0)), vtt_format(e));
            }
        }
        out.push(lines.join("\n"));
    }
    out.join("\n\n")
}

/// `hh:mm:ss.mmm` or `mm:ss.mmm` → ms.
fn vtt_time(value: &str) -> Option<i64> {
    let value = value.replace(',', ".");
    let (clock, millis) = value.split_once('.')?;
    let parts: Vec<i64> = clock
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let seconds = match parts.as_slice() {
        [h, m, s] => h * 3600 + m * 60 + s,
        [m, s] => m * 60 + s,
        _ => return None,
    };
    Some(seconds * 1000 + millis.parse::<i64>().ok()?)
}

fn vtt_format(ms: i64) -> String {
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000
    )
}

fn shift_ass(text: &str, offset_ms: i64) -> String {
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(body) = line.strip_prefix("Dialogue:") {
            let fields: Vec<&str> = body.splitn(4, ',').collect();
            if let [layer, start, end, rest] = fields.as_slice()
                && let (Some(s), Some(e)) = (ass_time(start), ass_time(end))
            {
                let (s, e) = (s - offset_ms, e - offset_ms);
                if e > 0 {
                    out.push(format!(
                        "Dialogue:{layer},{},{},{rest}",
                        ass_format(s.max(0)),
                        ass_format(e)
                    ));
                }
                continue;
            }
        }
        out.push(line.to_owned());
    }
    out.join("\n")
}

/// `h:mm:ss.cc` → ms.
fn ass_time(value: &str) -> Option<i64> {
    let (clock, centis) = value.trim().split_once('.')?;
    let parts: Vec<i64> = clock
        .split(':')
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    let [h, m, s] = parts.as_slice() else {
        return None;
    };
    Some((h * 3600 + m * 60 + s) * 1000 + centis.parse::<i64>().ok()? * 10)
}

fn ass_format(ms: i64) -> String {
    format!(
        "{}:{:02}:{:02}.{:02}",
        ms / 3_600_000,
        ms / 60_000 % 60,
        ms / 1000 % 60,
        ms % 1000 / 10
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_vtt_moves_and_drops_cues() {
        let text = "WEBVTT\n\n00:33.720 --> 00:35.880\nPrvní\n\n01:00:01.000 --> 01:00:02.500 line:90%\nDruhý\n";
        let shifted = shift(text, SubtitleOutput::WebVtt, 34_000);
        assert!(shifted.starts_with("WEBVTT"));
        assert!(shifted.contains("00:00:00.000 --> 00:00:01.880\nPrvní"));
        assert!(shifted.contains("00:59:27.000 --> 00:59:28.500 line:90%\nDruhý"));
        let later = shift(text, SubtitleOutput::WebVtt, 40_000);
        assert!(!later.contains("První"));
        assert!(later.contains("Druhý"));
        assert_eq!(shift(text, SubtitleOutput::WebVtt, 0), text);
    }

    #[test]
    fn shift_ass_moves_dialogue() {
        let text = "[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:10.50,0:00:12.00,Default,,0,0,0,,Ahoj, světe\nDialogue: 0,0:00:01.00,0:00:02.00,Default,,0,0,0,,Pryč";
        let shifted = shift(text, SubtitleOutput::Ass, 5_000);
        assert!(shifted.contains("Dialogue: 0,0:00:05.50,0:00:07.00,Default,,0,0,0,,Ahoj, světe"));
        assert!(!shifted.contains("Pryč"));
        assert!(shifted.starts_with("[Events]"));
    }

    #[test]
    fn detects_czech_encodings() {
        let text = "Příliš žluťoučký kůň úpěl ďábelské ódy. Šťastný Žofín.";
        for encoding in [WINDOWS_1250, ISO_8859_2] {
            let (bytes, _, _) = encoding.encode(text);
            assert_eq!(detect_encoding(&bytes), encoding, "{}", encoding.name());
            assert_eq!(decode_text(&bytes).0, text);
        }
        assert_eq!(detect_encoding(text.as_bytes()), UTF_8);
        // Slovak ľ (0xBE in CP1250) without š/ž stays CP1250
        let (bytes, _, _) = WINDOWS_1250.encode("ľúbiť");
        assert_eq!(decode_text(&bytes).0, "ľúbiť");
    }

    #[test]
    fn guesses_language_from_text() {
        let cze =
            "Dlouho jsem tě tu neviděla. Příliš žluťoučký kůň. Řekni mi, kde jsi byl. ".repeat(5);
        assert_eq!(guess_language(&cze), Some("cze"));
        let slo =
            "Ľúbim ťa, pôjdeme domov. Čo sa stalo? Mäso je na stole, ľudia čakajú. ".repeat(5);
        assert_eq!(guess_language(&slo), Some("slo"));
        let eng = "What is it? I don't know what you want, and the door is open. ".repeat(10);
        assert_eq!(guess_language(&eng), Some("eng"));
        assert_eq!(
            guess_language("1\n00:00:01,000 --> 00:00:02,000\n♪\n"),
            None
        );
    }

    #[test]
    fn strips_bom() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice("1\nžluť".as_bytes());
        assert_eq!(decode_text(&bytes), ("1\nžluť".to_owned(), "UTF-8"));
        let utf16: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("ťuk".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(decode_text(&utf16).0, "ťuk");
    }

    #[test]
    fn args_for_embedded_and_text() {
        let input = FfmpegInput {
            input: "http://127.0.0.1/x".into(),
            pre_input_args: vec!["-headers".into(), "A: b".into()],
            is_network: true,
        };
        let a = convert_args(
            &SubtitleInput::Stream {
                input: &input,
                index: 3,
            },
            SubtitleOutput::WebVtt,
        );
        let joined = a.join(" ");
        assert!(
            joined
                .contains("-nostdin -loglevel error -headers A: b -i http://127.0.0.1/x -map 0:3")
        );
        assert!(joined.ends_with("-c:s webvtt -f webvtt pipe:1"));
        let a = convert_args(
            &SubtitleInput::Text {
                text: "",
                format: "srt",
            },
            SubtitleOutput::Ass,
        );
        assert!(!a.contains(&"-nostdin".to_owned()));
        assert!(a.join(" ").contains("-f srt -i pipe:0"));
    }
}
