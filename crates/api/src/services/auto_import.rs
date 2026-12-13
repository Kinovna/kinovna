//! Clear findings go straight into the library (scan and folder watching): a file in the folder of a title that
//! is already in the library is added automatically and does not go to the approval queue.
//!
//! "Clear" means:
//! - **episode**: the nearest folder above the file in which the library has files belongs to a single
//!   series, the season and episode are clear from the name (not a multi-episode file), and the metadata knows the episode;
//! - **movie**: the file lies directly in the folder of a single movie from the library (another version) and the year
//!   in the name matches the movie's year.
//!
//! A new title (no title from the library in the folder yet) is added when it can be recognized unambiguously
//! on TMDB (setting `media.auto_identify`, like Jellyfin): the name and year match exactly a single
//! result (Czech or original title, ignoring diacritics). A movie by the file name,
//! a series by its folder ("Specialisté (2017)"); without a year nothing is guessed.
//!
//! Everything else (multiple titles in a folder, no episode number, samples and extras, an ambiguous
//! name) stays in the approval queue. It is added through the same flow as a manual addition
//! (`HostImport`).

use std::collections::{HashMap, HashSet};

use kinovna_db::roots::{self, RootRow, TitleInFolder};
use kinovna_domain::settings::keys;
use kinovna_extensions::import::{ImportRequest, ImportStatus, LibraryImport};
use kinovna_extensions::parser::ParsedName;
use kinovna_extensions::types::ItemKind;
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;

use crate::error::AppResult;
use crate::routes::admin_items::{TmdbCandidate, source_candidates};
use crate::services::external_ids::IMDB;
use crate::services::library;
use crate::services::library::TMDB;
use crate::services::library_import::{HostImport, find_episode};
use crate::state::AppState;

/// Origin of the change in the log.
const ORIGIN: &str = "scan";

/// Folders with bonus content (Plex/Jellyfin convention), not a title version.
const EXTRA_FOLDERS: &[&str] = &[
    "extras",
    "featurettes",
    "behind the scenes",
    "deleted scenes",
    "interviews",
    "scenes",
    "shorts",
    "trailers",
    "bonus",
    "other",
    "sample",
    "samples",
];

/// Sample or trailer by file name (`film-sample.mkv`, `film.trailer.mp4`).
fn is_extra(rel_path: &str) -> bool {
    let lower = rel_path.to_lowercase();
    let mut segments: Vec<&str> = lower.split('/').collect();
    let file = segments.pop().unwrap_or_default();
    if segments.iter().any(|s| EXTRA_FOLDERS.contains(s)) {
        return true;
    }
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    ["sample", "trailer"].iter().any(|word| {
        stem == *word
            || [" ", "-", ".", "_"]
                .iter()
                .any(|sep| stem.ends_with(&format!("{sep}{word}")))
    })
}

/// Folders above the file, nearest first (without the root itself).
fn ancestors(rel_path: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut current = rel_path;
    while let Some((parent, _)) = current.rsplit_once('/') {
        out.push(parent);
        current = parent;
    }
    out
}

/// Name for comparison: lowercase without diacritics and punctuation, "Beatles Anthology, The"
/// = „The Beatles Anthology“, `&` = `and`.
fn comparable(title: &str) -> String {
    let lower = title.trim().to_lowercase();
    let lower = ["the", "a", "an"]
        .iter()
        .find_map(|article| {
            lower
                .strip_suffix(&format!(", {article}"))
                .map(|rest| format!("{article} {rest}"))
        })
        .unwrap_or(lower);
    // apostrophes vanish from file names ("Mickey's" → "Mickeys", "L’Arnaqueuse" → "LArnaqueuse"): drop
    // them instead of splitting the word; letters without a decomposition ("Bølgen") are spelled out
    let mut plain = String::with_capacity(lower.len());
    for c in lower.replace('&', " and ").nfd() {
        match c {
            '\'' | '’' | '‘' | '`' | '´' | 'ʼ' => {}
            'ø' => plain.push('o'),
            'æ' => plain.push_str("ae"),
            'œ' => plain.push_str("oe"),
            'ß' => plain.push_str("ss"),
            'ł' => plain.push('l'),
            'đ' | 'ð' => plain.push('d'),
            'þ' => plain.push_str("th"),
            'ı' => plain.push('i'),
            c if unicode_normalization::char::is_combining_mark(c) => {}
            c => plain.push(c),
        }
    }
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// How many source errors in a row before the run stops asking it (one missed response is not enough).
const SOURCE_FAILURES: u32 = 3;

/// The candidate's year matches the year from the file. A movie search on TMDB with a year returns movies with
/// any release in that year (e.g. the Czech one), the main year tends to be earlier (festival):
/// so a movie may be up to 3 years older. A series matches the year of its first episode exactly.
pub(crate) fn year_fits(candidate: Option<u16>, year: u16, kind: ItemKind) -> bool {
    match (candidate, kind) {
        // the year in a folder is often the production year (a year before the TMDB release), or the other way round
        // a later Czech release (up to 3 years)
        (Some(c), ItemKind::Movie) => c <= year + 1 && year.saturating_sub(c) <= 3,
        (Some(c), _) => c == year,
        (None, _) => false,
    }
}

/// The single source candidate whose title (Czech or original) matches exactly and whose year fits
/// (returns the source ID).
fn unique_match(
    candidates: &[TmdbCandidate],
    title: &str,
    year: u16,
    kind: ItemKind,
) -> Option<String> {
    let wanted = comparable(title);
    let matching: Vec<&TmdbCandidate> = candidates
        .iter()
        .filter(|c| year_fits(c.year, year, kind))
        .filter(|c| {
            comparable(&c.title) == wanted
                || c.original_title.as_deref().map(comparable).as_deref() == Some(wanted.as_str())
        })
        .filter(|c| !c.external_id.is_empty())
        .collect();
    let single = |list: &[&TmdbCandidate]| {
        let mut ids: Vec<&str> = list.iter().map(|c| c.external_id.as_str()).collect();
        ids.dedup();
        match ids.as_slice() {
            [id] => Some((*id).to_owned()),
            _ => None,
        }
    };
    // multiple titles with the same name and year: the clear one is the only one already in the library
    single(&matching).or_else(|| {
        let in_library: Vec<&TmdbCandidate> = matching
            .iter()
            .copied()
            .filter(|c| c.existing_item_id.is_some())
            .collect();
        single(&in_library)
    })
}

/// Title at a metadata source: (source, ID).
type Source = (String, String);

/// Source ID written in a folder or file name (Jellyfin/Plex/Radarr convention): `[tmdbid-1535733]`,
/// `{tmdb-1535733}`, `[imdbid-tt0109830]`, `{imdb-tt0109830}`. The segment nearest to the file wins.
fn tagged_source(segments: &[&str]) -> Option<Source> {
    for segment in segments {
        let lower = segment.to_lowercase();
        let mut rest = lower.as_str();
        while let Some(start) = rest.find(['[', '{']) {
            rest = &rest[start + 1..];
            let Some(end) = rest.find([']', '}']) else {
                break;
            };
            let tag = rest[..end].trim();
            rest = &rest[end + 1..];
            let Some((key, value)) = tag.split_once(['-', '=']) else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "tmdbid" | "tmdb"
                    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    return Some((TMDB.to_owned(), value.to_owned()));
                }
                "imdbid" | "imdb"
                    if value.len() > 2
                        && value.starts_with("tt")
                        && value[2..].bytes().all(|b| b.is_ascii_digit()) =>
                {
                    return Some((IMDB.to_owned(), value.to_owned()));
                }
                _ => {}
            }
        }
    }
    None
}

/// Source of a library title: TMDB, otherwise IMDb, otherwise the metadata source the title was
/// created from (its ID from the external IDs table).
fn source_of(title: &TitleInFolder) -> Option<Source> {
    if let Some(tmdb) = title.tmdb_id {
        return Some((TMDB.to_owned(), tmdb.to_string()));
    }
    if let Some(imdb) = &title.imdb_id {
        return Some((IMDB.to_owned(), imdb.clone()));
    }
    Some((title.metadata_source.clone()?, title.source_ref.clone()?))
}

/// What is done with the finding.
#[derive(Debug, PartialEq, Eq)]
enum Target {
    Episode {
        source: Source,
        /// Series from the library (`None` = new, recognized on TMDB).
        series_id: Option<Uuid>,
        season: u16,
        episode: u16,
    },
    Movie {
        source: Source,
    },
}

/// Decision about the title of the nearest folder (`direct` = the file lies directly in it).
fn decide(title: &TitleInFolder, direct: bool, parsed: &ParsedName) -> Option<Target> {
    let source = source_of(title)?;
    match title.kind.as_str() {
        "series" => {
            let (season, episode) = (parsed.season?, parsed.episode?);
            if parsed.episode_end.is_some_and(|end| end != episode) {
                return None;
            }
            Some(Target::Episode {
                source,
                series_id: Some(title.id),
                season,
                episode,
            })
        }
        "movie" => {
            let same_year =
                parsed.year.is_some() && parsed.year.map(i32::from) == title.year.map(i32::from);
            (direct && parsed.season.is_none() && same_year).then_some(Target::Movie { source })
        }
        _ => None,
    }
}

/// Automatic adding during one scan (folder titles and refreshed metadata in the cache).
#[derive(Default)]
pub struct AutoImport {
    titles: HashMap<(Uuid, String), Vec<TitleInFolder>>,
    /// Series whose metadata has already been refreshed during the run (a new episode).
    refreshed: HashSet<Uuid>,
    /// Recognized titles (series?, name, year) → TMDB ID, `None` = ambiguous.
    identified: HashMap<(bool, String, u16), Option<Source>>,
    /// Source errors in a row; after `SOURCE_FAILURES` the rest of the run goes without the source.
    failures: HashMap<String, u32>,
}

impl AutoImport {
    async fn titles(
        &mut self,
        state: &AppState,
        root_id: Uuid,
        dir: &str,
    ) -> AppResult<&[TitleInFolder]> {
        let key = (root_id, dir.to_owned());
        if !self.titles.contains_key(&key) {
            let found = roots::titles_under(state.db(), root_id, dir, 2).await?;
            self.titles.insert(key.clone(), found);
        }
        Ok(&self.titles[&key])
    }

    /// Title and target for a file, `None` = not clear.
    async fn target(
        &mut self,
        state: &AppState,
        root_id: Uuid,
        rel_path: &str,
    ) -> AppResult<Option<Target>> {
        if is_extra(rel_path) {
            return Ok(None);
        }
        let Some(parsed) = state.extensions().parse_name(rel_path).await else {
            return Ok(None);
        };
        for (level, dir) in ancestors(rel_path).into_iter().enumerate() {
            let titles = self.titles(state, root_id, dir).await?;
            match titles {
                [] => continue,
                [title] => return Ok(decide(title, level == 0, &parsed)),
                // multiple titles (e.g. a "Shows" folder): none of them is from the library
                _ => break,
            }
        }
        if !state.settings().snapshot().bool(keys::AUTO_IDENTIFY) {
            return Ok(None);
        }
        self.identify_new(state, rel_path, &parsed).await
    }

    /// New title recognized on TMDB (the name and year match a single result).
    async fn identify_new(
        &mut self,
        state: &AppState,
        rel_path: &str,
        parsed: &ParsedName,
    ) -> AppResult<Option<Target>> {
        let dirs = ancestors(rel_path);
        let name = |path: &'_ str| -> String { path.rsplit('/').next().unwrap_or(path).to_owned() };
        let episode_file = parsed.season.is_some() || parsed.episode.is_some();
        // an ID in the name ("Sicko (2025) [tmdbid-1535733]") is unambiguous: a movie by its file or folder,
        // a series by any folder above the episode
        let tagged_segments: Vec<String> = if episode_file {
            dirs.iter().map(|d| name(d)).collect()
        } else {
            std::iter::once(name(rel_path))
                .chain(dirs.first().map(|d| name(d)))
                .collect()
        };
        let tagged_refs: Vec<&str> = tagged_segments.iter().map(String::as_str).collect();
        let tagged = tagged_source(&tagged_refs)
            .filter(|(source, _)| state.extensions().metadata_provider(source).is_some());
        if let (Some(season), Some(episode)) = (parsed.season, parsed.episode) {
            if parsed.episode_end.is_some_and(|end| end != episode) {
                return Ok(None);
            }
            if let Some(source) = tagged {
                tracing::info!(
                    path = rel_path,
                    source = source.0,
                    id = source.1,
                    "series identified by the ID in its folder"
                );
                return Ok(Some(Target::Episode {
                    source,
                    series_id: None,
                    season,
                    episode,
                }));
            }
            // series by the nearest folder with a year ("Shows/Dark (2017)/Season 01")
            let mut series_folder = None;
            for dir in dirs {
                if let Some(p) = state.extensions().parse_name(dir).await
                    && let Some(year) = p.year
                {
                    series_folder = Some((p.title, year));
                    break;
                }
            }
            let Some((title, year)) = series_folder else {
                return Ok(None);
            };
            let found = self.identify(state, ItemKind::Series, &title, year).await?;
            return Ok(found.map(|source| Target::Episode {
                source,
                series_id: None,
                season,
                episode,
            }));
        }
        if parsed.season.is_some() {
            return Ok(None);
        }
        if let Some(source) = tagged {
            tracing::info!(
                path = rel_path,
                source = source.0,
                id = source.1,
                "movie identified by the ID in its name"
            );
            return Ok(Some(Target::Movie { source }));
        }
        let Some(year) = parsed.year else {
            return Ok(None);
        };
        if let Some(found) = self
            .identify(state, ItemKind::Movie, &parsed.title, year)
            .await?
        {
            return Ok(Some(Target::Movie { source: found }));
        }
        // release names lose punctuation and letters ("Bolgen.2015…" in "Bølgen (2015)"): the movie
        // folder with the same year names it properly
        if let Some(dir) = dirs.first()
            && let Some(folder) = state.extensions().parse_name(dir).await
            && folder.year == Some(year)
            && folder.season.is_none()
            && comparable(&folder.title) != comparable(&parsed.title)
            && let Some(found) = self
                .identify(state, ItemKind::Movie, &folder.title, year)
                .await?
        {
            return Ok(Some(Target::Movie { source: found }));
        }
        Ok(None)
    }

    async fn identify(
        &mut self,
        state: &AppState,
        kind: ItemKind,
        title: &str,
        year: u16,
    ) -> AppResult<Option<Source>> {
        if title.trim().is_empty() {
            return Ok(None);
        }
        let key = (kind == ItemKind::Series, comparable(title), year);
        if let Some(hit) = self.identified.get(&key) {
            return Ok(hit.clone());
        }
        // TMDB first, then other sources (IMDb from a plugin) as a fallback
        let mut sources: Vec<String> = vec![TMDB.to_owned()];
        for provider in state.extensions().metadata_providers() {
            if provider.id() != TMDB && provider.supports().contains(&kind) {
                sources.push(provider.id().to_owned());
            }
        }
        let mut found = None;
        for source in sources {
            if self.failures.get(&source).copied().unwrap_or(0) >= SOURCE_FAILURES {
                continue;
            }
            match source_candidates(state, &source, title, kind, Some(year)).await {
                Ok(candidates) => {
                    self.failures.remove(&source);
                    if let Some(id) = unique_match(&candidates, title, year, kind) {
                        found = Some((source, id));
                        break;
                    }
                }
                Err(err) => {
                    tracing::debug!(source, error = %err, "identification failed at this source");
                    *self.failures.entry(source).or_default() += 1;
                    // an outage is not "the title does not exist": the result is not remembered
                    return Ok(None);
                }
            }
        }
        if let Some((source, id)) = &found {
            tracing::info!(title, year, source, id, "new title identified");
        }
        self.identified.insert(key, found.clone());
        Ok(found)
    }

    /// The episode is in the series metadata (otherwise metadata is refreshed once per run and tried again).
    async fn episode_known(
        &mut self,
        state: &AppState,
        series_id: Uuid,
        season: u16,
        episode: u16,
    ) -> AppResult<bool> {
        let Some(series) = kinovna_db::items::get(state.db(), series_id).await? else {
            return Ok(false);
        };
        if find_episode(state, &series, season, episode)
            .await?
            .is_some()
        {
            return Ok(true);
        }
        if self.refreshed.insert(series_id) {
            library::refresh(state, series_id).await?;
            if find_episode(state, &series, season, episode)
                .await?
                .is_some()
            {
                return Ok(true);
            }
        }
        // even a refresh did not bring the episode (a series from Jellyfin is not refreshed, the source does not
        // have the episode yet): the series and number are clear, the episode is created
        library::ensure_episode(state, &series, season, episode).await?;
        Ok(true)
    }

    /// Adds a clear finding to the library. `true` = added (does not belong in the queue). An add error
    /// (broken file, unavailable analysis) is only logged and the finding goes to the queue.
    pub async fn try_add(&mut self, state: &AppState, root: &RootRow, rel_path: &str) -> bool {
        match self.add(state, root, rel_path).await {
            Ok(added) => added,
            Err(err) => {
                tracing::warn!(path = rel_path, error = %err, "automatic import failed, file goes to the queue");
                false
            }
        }
    }

    async fn add(&mut self, state: &AppState, root: &RootRow, rel_path: &str) -> AppResult<bool> {
        let Some(target) = self.target(state, root.id, rel_path).await? else {
            return Ok(false);
        };
        let request = match target {
            Target::Episode {
                source,
                series_id,
                season,
                episode,
            } => {
                // a new series brings all episodes from TMDB, missing ones are reported by the import
                if let Some(series_id) = series_id
                    && !self
                        .episode_known(state, series_id, season, episode)
                        .await?
                {
                    return Ok(false);
                }
                ImportRequest {
                    kind: ItemKind::Series,
                    tmdb_id: 0,
                    season: Some(season),
                    episode: Some(episode),
                    root_id: root.id,
                    rel_path: rel_path.to_owned(),
                    label: None,
                    provider: Some(source.0),
                    external_id: Some(source.1),
                    air_date: None,
                }
            }
            Target::Movie { source } => ImportRequest {
                kind: ItemKind::Movie,
                tmdb_id: 0,
                season: None,
                episode: None,
                root_id: root.id,
                rel_path: rel_path.to_owned(),
                label: None,
                provider: Some(source.0),
                external_id: Some(source.1),
                air_date: None,
            },
        };
        let outcome = HostImport(state.clone())
            .import(ORIGIN, request)
            .await
            .map_err(|e| crate::error::AppError::Unavailable(e.to_string()))?;
        if outcome.status == ImportStatus::Added {
            tracing::info!(root = %root.name, path = rel_path, "found file added to the library automatically");
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(season: Option<u16>, episode: Option<u16>, year: Option<u16>) -> ParsedName {
        ParsedName {
            kind_hint: None,
            title: "x".into(),
            year,
            season,
            episode,
            episode_end: None,
            edition: None,
            resolution: None,
            source_tags: Vec::new(),
        }
    }

    fn title(kind: &str, year: Option<i16>) -> TitleInFolder {
        TitleInFolder {
            id: Uuid::nil(),
            kind: kind.into(),
            tmdb_id: Some(1),
            imdb_id: None,
            year,
            metadata_source: None,
            source_ref: None,
        }
    }

    fn candidate(id: i64, title: &str, original: Option<&str>, year: u16) -> TmdbCandidate {
        TmdbCandidate {
            tmdb_id: id,
            provider: "tmdb".into(),
            external_id: id.to_string(),
            kind: "movie".into(),
            title: title.into(),
            original_title: original.map(Into::into),
            year: Some(year),
            overview: None,
            poster_url: None,
            existing_item_id: None,
            url: None,
        }
    }

    #[test]
    fn same_name_and_year_prefers_the_title_in_the_library() {
        let mut ours = candidate(869291, "Cuckoo", None, 2024);
        let other = candidate(1111, "Cuckoo", None, 2024);
        assert_eq!(
            unique_match(
                &[ours.clone(), other.clone()],
                "Cuckoo",
                2024,
                ItemKind::Movie
            ),
            None,
            "two films of the same name and year"
        );
        ours.existing_item_id = Some(Uuid::nil());
        assert_eq!(
            unique_match(&[ours, other], "Cuckoo", 2024, ItemKind::Movie).as_deref(),
            Some("869291")
        );
    }

    #[test]
    fn title_from_another_source_keeps_its_id() {
        let mut t = title("movie", Some(2001));
        t.tmdb_id = None;
        assert_eq!(source_of(&t), None);
        t.metadata_source = Some("csfd".into());
        t.source_ref = Some("1234".into());
        assert_eq!(source_of(&t), Some(("csfd".into(), "1234".into())));
        t.imdb_id = Some("tt1".into());
        assert_eq!(source_of(&t), Some(("imdb".into(), "tt1".into())));
    }

    #[test]
    fn titles_compare_without_diacritics_and_articles() {
        assert_eq!(
            comparable("Cien Años de Soledad"),
            comparable("Cien Anos De Soledad")
        );
        assert_eq!(
            comparable("Beatles Anthology, The"),
            comparable("The Beatles Anthology")
        );
        assert_eq!(comparable("Slunce, seno, jahody"), "slunce seno jahody");
        assert_ne!(comparable("Dune"), comparable("Dune Part Two"));
        // release names drop apostrophes and letters like ø (real Found files from production)
        assert_eq!(
            comparable("Mickey's Twice Upon a Christmas"),
            comparable("Mickeys Twice Upon a Christmas")
        );
        assert_eq!(comparable("L’Arnaqueuse"), comparable("LArnaqueuse"));
        assert_eq!(
            comparable("SCTV: The Greatest Show You've Never Heard Of"),
            comparable("SCTV The Greatest Show Youve Never Heard Of")
        );
        assert_eq!(comparable("Bølgen"), comparable("Bolgen"));
        assert_eq!(
            comparable("Smørrebrød Æble Straße"),
            "smorrebrod aeble strasse"
        );
    }

    #[test]
    fn ids_in_names_identify_the_title() {
        assert_eq!(
            tagged_source(&["Sicko.2025.1080p.mkv", "Sicko (2025) [tmdbid-1535733]"]),
            Some(("tmdb".to_owned(), "1535733".to_owned()))
        );
        assert_eq!(
            tagged_source(&["Dark (2017) {imdb-tt5753856}"]),
            Some(("imdb".to_owned(), "tt5753856".to_owned()))
        );
        assert_eq!(
            tagged_source(&["X [tmdb=42]"]),
            Some(("tmdb".to_owned(), "42".to_owned()))
        );
        assert_eq!(
            tagged_source(&["Film (2020) [1080p]", "[tmdbid-abc]"]),
            None
        );
        assert_eq!(tagged_source(&["Film [imdbid-123]"]), None);
    }

    #[test]
    fn only_a_single_exact_match_is_identified() {
        let results = [
            candidate(1, "Duna", Some("Dune"), 2021),
            candidate(2, "Duna", Some("Dune"), 1984),
            candidate(3, "Duna: Část druhá", Some("Dune: Part Two"), 2024),
        ];
        let movie = ItemKind::Movie;
        assert_eq!(
            unique_match(&results, "Dune", 2021, movie),
            Some("1".to_owned())
        );
        assert_eq!(
            unique_match(&results, "Duna", 1984, movie),
            Some("2".to_owned())
        );
        // later release here (file 2023, TMDB 2021)
        assert_eq!(
            unique_match(&results, "Dune", 2023, movie),
            Some("1".to_owned())
        );
        // a year before the release, too late, or just a similar name
        // production year a year before the TMDB release
        assert_eq!(
            unique_match(&results, "Dune", 2020, movie),
            Some("1".to_owned())
        );
        assert_eq!(unique_match(&results, "Dune", 2019, movie), None);
        assert_eq!(unique_match(&results, "Dune", 2026, movie), None);
        assert_eq!(unique_match(&results, "Dune Part", 2024, movie), None);
        // series only exactly
        assert_eq!(unique_match(&results, "Dune", 2022, ItemKind::Series), None);
        // two different titles with the same name and year: ambiguous
        let twins = [
            candidate(7, "Ona", None, 2013),
            candidate(8, "Ona", None, 2013),
        ];
        assert_eq!(unique_match(&twins, "Ona", 2013, movie), None);
    }

    #[test]
    fn extras_and_samples_are_never_clear() {
        assert!(is_extra("Movies/Dune (2021)/Extras/Making of.mkv"));
        assert!(is_extra("Movies/Dune (2021)/Dune-sample.mkv"));
        assert!(is_extra("Movies/Dune (2021)/dune.trailer.mp4"));
        assert!(!is_extra("Movies/Sampler (2020)/Sampler (2020).mkv"));
        assert!(!is_extra("Shows/X/Season 01/X S01E01.mkv"));
    }

    #[test]
    fn ancestors_from_nearest() {
        assert_eq!(
            ancestors("Shows/X (2017)/Season 02/x.mkv"),
            ["Shows/X (2017)/Season 02", "Shows/X (2017)", "Shows"]
        );
        assert!(ancestors("x.mkv").is_empty());
    }

    #[test]
    fn episodes_need_season_and_single_episode() {
        let series = title("series", Some(2017));
        assert_eq!(
            decide(&series, false, &parsed(Some(2), Some(28), None)),
            Some(Target::Episode {
                source: ("tmdb".to_owned(), "1".to_owned()),
                series_id: Some(Uuid::nil()),
                season: 2,
                episode: 28
            })
        );
        assert_eq!(decide(&series, false, &parsed(None, None, None)), None);
        let mut double = parsed(Some(1), Some(1), None);
        double.episode_end = Some(2);
        assert_eq!(decide(&series, false, &double), None);
    }

    #[test]
    fn movie_versions_only_in_the_same_folder_with_the_same_year() {
        let movie = title("movie", Some(2021));
        assert_eq!(
            decide(&movie, true, &parsed(None, None, Some(2021))),
            Some(Target::Movie {
                source: ("tmdb".to_owned(), "1".to_owned())
            })
        );
        // another movie in the collection, without a year, or one folder deeper: unclear
        assert_eq!(decide(&movie, true, &parsed(None, None, Some(1962))), None);
        assert_eq!(decide(&movie, true, &parsed(None, None, None)), None);
        assert_eq!(decide(&movie, false, &parsed(None, None, Some(2021))), None);
    }
}
