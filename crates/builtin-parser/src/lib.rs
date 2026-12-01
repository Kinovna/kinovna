//! Default file name parser (server specification 5.7). Serves only as a suggestion:
//! for mapping files to episodes and for TMDB match suggestions. The user always decides.

use std::sync::LazyLock;

use kinovna_extensions::parser::{NameParser, ParsedName};
use kinovna_extensions::types::ItemKind;
use regex::Regex;

pub const PARSER_ID: &str = "default";

/// Extensions that are stripped from the file name.
const EXTENSIONS: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "mov", "ts", "m2ts", "webm", "wmv", "mpg", "mpeg", "iso", "srt",
    "ass",
];

/// Uninformative file names: the name of the parent folder is used instead.
const UNINFORMATIVE: &[&str] = &[
    "movie", "film", "video", "sample", "main", "feature", "title", "index",
];

static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[[^\]]*\]|\{[^}]*\}").unwrap());
/// S01E02, s1e2, S01E01-E02, S01E01E02, S01E01-02
static SXXEYY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bS(\d{1,2})[ ._-]?E(\d{1,4})(?:(?:[ ._-]?E|-)(\d{1,4}))?\b").unwrap()
});
/// 1x02, 1x02-1x03
static NXNN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(\d{1,2})x(\d{2,3})(?:-(?:\d{1,2}x)?(\d{2,3}))?\b").unwrap()
});
/// Standalone episode number (only with the season from the folder): "E05", "Ep 05", "05 - Title"
static EPISODE_ONLY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^(?:e|ep|episode|epizoda|díl)?[ ._]?(\d{1,3})\b").unwrap());
static SEASON_DIR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:season|série|serie|sezóna|sezona|řada|rada|staffel|saison)[ ._-]*(\d{1,2})$|^S(\d{1,2})$")
        .unwrap()
});
static YEAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\(?((?:19|20)\d{2})\)?$").unwrap());
static RESOLUTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(\d{3,4})[pi]$").unwrap());

/// Source tags: (lowercase form in the name, normalized form).
const SOURCE_TAGS: &[(&str, &str)] = &[
    ("bluray", "BluRay"),
    ("blu-ray", "BluRay"),
    ("bdrip", "BDRip"),
    ("brrip", "BRRip"),
    ("remux", "REMUX"),
    ("web-dl", "WEB-DL"),
    ("webdl", "WEB-DL"),
    ("webrip", "WEBRip"),
    ("web", "WEB"),
    ("hdtv", "HDTV"),
    ("dvdrip", "DVDRip"),
    ("dvd", "DVD"),
    ("hdrip", "HDRip"),
    ("uhd", "UHD"),
];

/// Other technical tags that end the title (without being stored).
const TECH_TAGS: &[&str] = &[
    "4k",
    "hdr",
    "hdr10",
    "hdr10plus",
    "hdr10+",
    "dv",
    "dovi",
    "hevc",
    "x264",
    "x265",
    "h264",
    "h265",
    "avc",
    "10bit",
    "8bit",
    "aac",
    "ac3",
    "dts",
    "truehd",
    "atmos",
    "ddp",
    "dd",
    "eac3",
    "flac",
    "multi",
    "cz",
    "czech",
    "dabing",
    "titulky",
    "proper",
    "repack",
    "internal",
    "limited",
    "complete",
    "sdr",
    "imax",
];

const EDITIONS: &[(&str, &str)] = &[
    ("director's cut", "Director's Cut"),
    ("directors cut", "Director's Cut"),
    ("extended cut", "Extended"),
    ("extended edition", "Extended"),
    ("extended", "Extended"),
    ("remastered", "Remastered"),
    ("unrated", "Unrated"),
    ("uncut", "Uncut"),
    ("theatrical", "Theatrical"),
    ("special edition", "Special Edition"),
    ("final cut", "Final Cut"),
    ("imax", "IMAX"),
];

fn strip_extension(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, ext)) if EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()) => stem,
        _ => name,
    }
}

/// Dots and underscores to spaces, without group tags in square brackets.
fn normalize(name: &str) -> String {
    let without_groups = BRACKETS.replace_all(name, " ");
    let spaced: String = without_groups
        .chars()
        .map(|c| if c == '.' || c == '_' { ' ' } else { c })
        .collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Title cleanup: without leading/trailing separators and brackets.
fn clean_title(s: &str) -> String {
    s.trim_matches(|c: char| c.is_whitespace() || "-–—:,(".contains(c))
        .trim()
        .to_owned()
}

fn token_kind(token: &str) -> Option<TokenKind> {
    let lower = token.to_ascii_lowercase();
    let bare = lower.trim_matches(|c: char| "()[]".contains(c));
    if RESOLUTION.is_match(bare) || bare == "4k" {
        return Some(TokenKind::Tech);
    }
    if SOURCE_TAGS.iter().any(|(t, _)| *t == bare) || TECH_TAGS.contains(&bare) {
        return Some(TokenKind::Tech);
    }
    // „WEB-DL-GROUP“, „x265-RARBG“
    if let Some((first, _)) = bare.split_once('-')
        && (SOURCE_TAGS.iter().any(|(t, _)| *t == first)
            || TECH_TAGS.contains(&first)
            || RESOLUTION.is_match(first))
    {
        return Some(TokenKind::Tech);
    }
    if YEAR.is_match(bare) || YEAR.is_match(token) {
        return Some(TokenKind::Year);
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Year,
    Tech,
}

struct Tech {
    resolution: Option<String>,
    source_tags: Vec<String>,
    edition: Option<String>,
}

fn tech_info(text: &str) -> Tech {
    let lower = text.to_ascii_lowercase();
    let mut resolution = None;
    let mut source_tags = Vec::new();
    for token in lower.split(|c: char| c.is_whitespace() || "()[]".contains(c)) {
        // "WEB-DL" is a whole tag, "x265-GROUP" is split on the hyphen
        let whole_is_tag = SOURCE_TAGS.iter().any(|(t, _)| *t == token);
        let parts: Vec<&str> = if whole_is_tag {
            vec![token]
        } else {
            std::iter::once(token).chain(token.split('-')).collect()
        };
        for part in parts {
            if resolution.is_none() {
                if part == "4k" {
                    resolution = Some("2160p".to_owned());
                } else if let Some(c) = RESOLUTION.captures(part) {
                    resolution = Some(format!("{}p", &c[1]));
                }
            }
            if let Some((_, tag)) = SOURCE_TAGS.iter().find(|(t, _)| *t == part)
                && !source_tags.iter().any(|s| s == tag)
            {
                source_tags.push((*tag).to_owned());
            }
        }
    }
    let edition = EDITIONS
        .iter()
        .find(|(needle, _)| lower.contains(needle))
        .map(|(_, e)| (*e).to_owned());
    Tech {
        resolution,
        source_tags,
        edition,
    }
}

/// Title and year from the part without the episode: title = text before the year or the first technical tag.
/// Year = last occurrence before the technical tags (a year at the start is part of the title, e.g. "1917").
fn title_and_year(text: &str) -> (String, Option<u16>) {
    let tokens: Vec<&str> = text.split(' ').filter(|t| !t.is_empty()).collect();
    let tech_at = tokens
        .iter()
        .position(|t| token_kind(t) == Some(TokenKind::Tech))
        .unwrap_or(tokens.len());
    let year_at = tokens[..tech_at]
        .iter()
        .enumerate()
        .rev()
        .find(|(i, t)| token_kind(t) == Some(TokenKind::Year) && (*i > 0 || t.starts_with('(')))
        .map(|(i, _)| i);
    let end = year_at.unwrap_or(tech_at);
    let year = year_at
        .and_then(|i| YEAR.captures(tokens[i]))
        .and_then(|c| c[1].parse().ok());
    // editions belong after the title
    let mut title = tokens[..end].join(" ");
    for (needle, _) in EDITIONS {
        if let Some(pos) = title.to_ascii_lowercase().find(needle)
            && pos > 0
        {
            title.truncate(pos);
        }
    }
    (clean_title(&title), year)
}

struct Episode {
    season: Option<u16>,
    episode: u16,
    episode_end: Option<u16>,
    /// Text before the episode marker (series title).
    before: String,
}

fn find_episode(text: &str) -> Option<Episode> {
    for re in [&*SXXEYY, &*NXNN] {
        if let Some(c) = re.captures(text) {
            let whole = c.get(0)?;
            let episode: u16 = c[2].parse().ok()?;
            let episode_end = c
                .get(3)
                .and_then(|m| m.as_str().parse().ok())
                .filter(|e| *e > episode);
            return Some(Episode {
                season: c[1].parse().ok(),
                episode,
                episode_end,
                before: text[..whole.start()].to_owned(),
            });
        }
    }
    None
}

fn season_from_dir(dir: &str) -> Option<u16> {
    let dir = normalize(dir);
    let c = SEASON_DIR.captures(dir.trim())?;
    c.get(1).or_else(|| c.get(2))?.as_str().parse().ok()
}

fn is_uninformative(title: &str) -> bool {
    let lower = title.to_lowercase();
    lower.is_empty()
        || UNINFORMATIVE.contains(&lower.as_str())
        || lower.chars().all(|c| c.is_ascii_digit() || c == ' ')
}

/// Parse of a relative path (separator `/`).
pub fn parse_path(path: &str) -> ParsedName {
    let segments: Vec<&str> = path.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    let Some((file, dirs)) = segments.split_last() else {
        return ParsedName::default();
    };
    let stem = strip_extension(file);
    let name = normalize(stem);
    let tech = tech_info(&name);

    // season from the folder; the folder above it is the series title
    let season_dir = dirs.iter().rposition(|d| season_from_dir(d).is_some());
    let dir_season = season_dir.and_then(|i| season_from_dir(dirs[i]));
    let series_dir = match season_dir {
        Some(i) if i > 0 => Some(dirs[i - 1]),
        Some(_) => None,
        None => dirs.last().copied(),
    };

    let episode = find_episode(&name).or_else(|| {
        // only an episode number in the file name, season from the folder
        dir_season?;
        let c = EPISODE_ONLY.captures(&name)?;
        Some(Episode {
            season: dir_season,
            episode: c[1].parse().ok()?,
            episode_end: None,
            before: String::new(),
        })
    });

    if let Some(ep) = episode {
        let (mut title, year) = title_and_year(&normalize(&ep.before));
        let mut year = year;
        if is_uninformative(&title)
            && let Some(dir) = series_dir
        {
            let (t, y) = title_and_year(&normalize(dir));
            title = t;
            year = year.or(y);
        }
        return ParsedName {
            kind_hint: Some(ItemKind::Episode),
            title,
            year,
            season: ep.season.or(dir_season),
            episode: Some(ep.episode),
            episode_end: ep.episode_end,
            edition: None,
            resolution: tech.resolution,
            source_tags: tech.source_tags,
        };
    }

    let (mut title, mut year) = title_and_year(&name);
    let mut edition = tech.edition;
    let (mut resolution, mut source_tags) = (tech.resolution, tech.source_tags);
    if is_uninformative(&title)
        && let Some(dir) = dirs.last()
    {
        let dir_name = normalize(dir);
        let (t, y) = title_and_year(&dir_name);
        let dir_tech = tech_info(&dir_name);
        title = t;
        year = year.or(y);
        edition = edition.or(dir_tech.edition);
        resolution = resolution.or(dir_tech.resolution);
        if source_tags.is_empty() {
            source_tags = dir_tech.source_tags;
        }
    }
    ParsedName {
        kind_hint: Some(ItemKind::Movie),
        title,
        year,
        season: None,
        episode: None,
        episode_end: None,
        edition,
        resolution,
        source_tags,
    }
}

/// Path from a URL for the parser: decoded path without query and fragment.
pub fn path_from_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let path = without_query
        .split_once("://")
        .map_or(without_query, |(_, rest)| {
            rest.split_once('/').map_or("", |(_, p)| p)
        });
    percent_encoding::percent_decode_str(path)
        .decode_utf8_lossy()
        .replace('+', " ")
}

pub struct DefaultNameParser;

impl NameParser for DefaultNameParser {
    fn id(&self) -> &str {
        PARSER_ID
    }

    fn priority(&self) -> i32 {
        0
    }

    fn parse(&self, path: &str) -> Option<ParsedName> {
        let parsed = parse_path(path);
        (!parsed.title.is_empty()).then_some(parsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_paths() {
        assert_eq!(
            path_from_url(
                "https://example.com/files/Duna%20(2021)/Duna.2021.1080p.mkv?token=abc#x"
            ),
            "files/Duna (2021)/Duna.2021.1080p.mkv"
        );
    }
}
