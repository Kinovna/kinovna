//! TMDB as a `MetadataProvider` (server specification 5.8).
//!
//! - Bearer token authentication (v4 Read Access Token) from live settings.
//! - An empty title or description in the primary language is filled in from the fallback language.
//! - Max. 30 requests per second, retry with exponential backoff on 429 and 5xx.

use std::sync::Arc;
use std::time::Duration;

use kinovna_domain::settings::keys;
use kinovna_extensions::host::SettingsView;
use kinovna_extensions::metadata::{
    Credit, CreditKind, CreditPerson, EpisodeMetadata, ImageKind, ImageRef, ItemMetadata,
    MetadataCandidate, MetadataProvider, PersonMetadata, SearchQuery, SeasonMetadata,
};
use kinovna_extensions::types::{ExternalId, ItemKind, Lang};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;
use tokio::time::Instant;

pub const PROVIDER_ID: &str = "tmdb";
pub const DEFAULT_BASE_URL: &str = "https://api.themoviedb.org";
pub const DEFAULT_IMAGE_BASE: &str = "https://image.tmdb.org/t/p/original";

/// 30 requests per second.
const MIN_INTERVAL: Duration = Duration::from_millis(34);
const MAX_RETRIES: u32 = 3;

pub struct TmdbProvider {
    http: reqwest::Client,
    base_url: String,
    image_base: String,
    settings: Arc<dyn SettingsView>,
    next_slot: Mutex<Instant>,
}

// ---------- TMDB responses ----------

#[derive(Deserialize)]
struct Page<T> {
    results: Vec<T>,
}

#[derive(Deserialize)]
struct SearchResult {
    id: i64,
    #[serde(alias = "name")]
    title: Option<String>,
    #[serde(alias = "original_name")]
    original_title: Option<String>,
    #[serde(alias = "first_air_date")]
    release_date: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
}

#[derive(Deserialize, Default)]
struct Genre {
    #[serde(default)]
    id: u32,
    name: String,
}

/// TMDB genre ID of Animation (the same for movies and series).
const ANIMATION_GENRE: u32 = 16;
/// Extra genre for Japanese animation: TMDB has no Anime genre, anime is listed as Animation.
const ANIME_GENRE: &str = "Anime";

#[derive(Deserialize, Default)]
struct ExternalIds {
    imdb_id: Option<String>,
}

#[derive(Deserialize, Default)]
struct ImageFile {
    file_path: String,
    width: Option<u32>,
    height: Option<u32>,
    iso_639_1: Option<String>,
}

#[derive(Deserialize, Default)]
struct Images {
    #[serde(default)]
    posters: Vec<ImageFile>,
    #[serde(default)]
    backdrops: Vec<ImageFile>,
    #[serde(default)]
    logos: Vec<ImageFile>,
}

/// Title keywords (movie: `keywords`, series: `results`).
#[derive(Deserialize, Default)]
struct Keywords {
    #[serde(default, alias = "results")]
    keywords: Vec<Genre>,
}

/// TMDB keywords that mark a title as adult content (erotica, porn).
const ADULT_KEYWORDS: &[&str] = &[
    "softcore",
    "erotic movie",
    "erotica",
    "porn parody",
    "pornographic video",
    "hardcore pornography",
    "sexploitation",
    "adult film",
];

#[derive(Deserialize)]
struct SeasonSummary {
    season_number: u16,
}

#[derive(Deserialize)]
struct Details {
    #[serde(alias = "name")]
    title: Option<String>,
    #[serde(alias = "original_name")]
    original_title: Option<String>,
    #[serde(alias = "first_air_date")]
    release_date: Option<String>,
    overview: Option<String>,
    runtime: Option<u16>,
    #[serde(default)]
    episode_run_time: Vec<u16>,
    #[serde(default)]
    genres: Vec<Genre>,
    #[serde(default)]
    external_ids: ExternalIds,
    /// Original language of the title (`sk`): its images are a fallback when missing in the server language
    /// and in English.
    #[serde(default)]
    original_language: Option<String>,
    /// Main poster and backdrop of the title (regardless of the image language).
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    backdrop_path: Option<String>,
    #[serde(default)]
    images: Images,
    #[serde(default)]
    seasons: Vec<SeasonSummary>,
    /// TMDB lists the title as adult content.
    #[serde(default)]
    adult: bool,
    #[serde(default)]
    keywords: Keywords,
    vote_average: Option<f32>,
    vote_count: Option<u32>,
    /// Movies: ratings by country and release type.
    #[serde(default)]
    release_dates: CountryResults<CountryReleases>,
    /// Series: content ratings by country.
    #[serde(default)]
    content_ratings: CountryResults<CountryRating>,
    /// Movies: cast and crew.
    #[serde(default)]
    credits: Option<MovieCredits>,
    /// Series: cast and crew across all seasons (roles and jobs with episode counts).
    #[serde(default)]
    aggregate_credits: Option<TvCredits>,
    /// Series: creators of the series.
    #[serde(default)]
    created_by: Vec<PersonRef>,
}

#[derive(Deserialize, Default)]
struct PersonRef {
    id: u64,
    name: String,
    profile_path: Option<String>,
}

#[derive(Deserialize)]
struct MovieCast {
    #[serde(flatten)]
    person: PersonRef,
    character: Option<String>,
    #[serde(default)]
    order: u16,
}

#[derive(Deserialize)]
struct MovieCrew {
    #[serde(flatten)]
    person: PersonRef,
    job: String,
}

#[derive(Deserialize, Default)]
struct MovieCredits {
    #[serde(default)]
    cast: Vec<MovieCast>,
    #[serde(default)]
    crew: Vec<MovieCrew>,
}

#[derive(Deserialize)]
struct TvRole {
    character: Option<String>,
    #[serde(default)]
    episode_count: u32,
}

#[derive(Deserialize)]
struct TvCast {
    #[serde(flatten)]
    person: PersonRef,
    #[serde(default)]
    roles: Vec<TvRole>,
    #[serde(default)]
    order: u16,
}

#[derive(Deserialize)]
struct TvJob {
    job: String,
    #[serde(default)]
    episode_count: u32,
}

#[derive(Deserialize)]
struct TvCrew {
    #[serde(flatten)]
    person: PersonRef,
    #[serde(default)]
    jobs: Vec<TvJob>,
}

#[derive(Deserialize, Default)]
struct TvCredits {
    #[serde(default)]
    cast: Vec<TvCast>,
    #[serde(default)]
    crew: Vec<TvCrew>,
}

#[derive(Deserialize)]
struct PersonDetails {
    id: u64,
    name: String,
    biography: Option<String>,
    birthday: Option<String>,
    deathday: Option<String>,
    place_of_birth: Option<String>,
    known_for_department: Option<String>,
    profile_path: Option<String>,
    imdb_id: Option<String>,
}

/// How many actors a title stores (sorted by role importance).
const MAX_CAST: usize = 25;
/// Creator jobs that Kinovna shows, in order of importance (and how many people per job).
const CREW_JOBS: &[(&str, usize)] = &[
    ("Director", 3),
    ("Screenplay", 3),
    ("Writer", 3),
    ("Story", 2),
    ("Novel", 2),
    ("Original Music Composer", 2),
    ("Director of Photography", 2),
    ("Producer", 3),
];

#[derive(Deserialize)]
struct CountryResults<T> {
    #[serde(default)]
    results: Vec<T>,
}

impl<T> Default for CountryResults<T> {
    fn default() -> Self {
        Self {
            results: Vec::new(),
        }
    }
}

#[derive(Default, Deserialize)]
struct CountryReleases {
    iso_3166_1: String,
    #[serde(default)]
    release_dates: Vec<Release>,
}

#[derive(Default, Deserialize)]
struct Release {
    #[serde(default)]
    certification: String,
}

#[derive(Default, Deserialize)]
struct CountryRating {
    iso_3166_1: String,
    #[serde(default)]
    rating: String,
}

/// Countries whose rating is used (the first with a rating wins).
const RATING_COUNTRIES: &[&str] = &["CZ", "SK", "DE", "GB", "US"];

/// Rating (`12`, `PG-13`, `TV-MA`, `FSK 16`…) as a viewer minimum age.
fn certification_age(country: &str, certification: &str) -> Option<u8> {
    let c = certification.trim().to_uppercase();
    if c.is_empty() || c == "NR" || c == "NOT RATED" {
        return None;
    }
    let mapped = match (country, c.as_str()) {
        ("US", "G" | "TV-Y" | "TV-G") => Some(0),
        ("US", "PG" | "TV-Y7" | "TV-Y7-FV" | "TV-PG") => Some(7),
        ("US", "PG-13") => Some(13),
        ("US", "TV-14") => Some(14),
        ("US", "R" | "TV-MA") => Some(17),
        ("US", "NC-17") => Some(18),
        ("GB", "U" | "UC") => Some(0),
        ("GB", "PG") => Some(8),
        ("GB", "12A") => Some(12),
        ("GB", "R18") => Some(18),
        (_, "U" | "AL" | "ALL" | "T" | "0+") => Some(0),
        _ => None,
    };
    mapped.or_else(|| {
        // numeric rating (CZ 12, DE 16, FSK 16, 15+)
        c.chars()
            .filter(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u8>()
            .ok()
            .filter(|n| *n <= 21)
    })
}

impl Details {
    /// Genre names in the requested language; Japanese animation also gets `Anime`, so the genre
    /// filter can tell it from other animation.
    fn genre_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.genres.iter().map(|g| g.name.clone()).collect();
        let anime = self.original_language.as_deref() == Some("ja")
            && self.genres.iter().any(|g| g.id == ANIMATION_GENRE);
        if anime && !names.iter().any(|n| n == ANIME_GENRE) {
            names.push(ANIME_GENRE.to_owned());
        }
        names
    }

    /// Rating and vote count; with no votes the average is 0, which is not a rating.
    fn rating(&self) -> Option<(f32, u32)> {
        match (self.vote_average, self.vote_count) {
            (Some(avg), Some(votes)) if votes > 0 => Some(((avg * 10.0).round() / 10.0, votes)),
            _ => None,
        }
    }

    /// Adult content: the TMDB flag or an erotica/porn keyword.
    fn is_adult(&self) -> bool {
        self.adult
            || self.keywords.keywords.iter().any(|k| {
                ADULT_KEYWORDS
                    .iter()
                    .any(|a| k.name.eq_ignore_ascii_case(a))
            })
    }

    /// Minimum age from the first rating among the `RATING_COUNTRIES` countries.
    fn age_rating(&self) -> Option<u8> {
        RATING_COUNTRIES.iter().find_map(|country| {
            let movie = self
                .release_dates
                .results
                .iter()
                .filter(|r| r.iso_3166_1 == *country)
                .flat_map(|r| r.release_dates.iter())
                .find_map(|d| certification_age(country, &d.certification));
            movie.or_else(|| {
                self.content_ratings
                    .results
                    .iter()
                    .filter(|r| r.iso_3166_1 == *country)
                    .find_map(|r| certification_age(country, &r.rating))
            })
        })
    }
}

#[derive(Deserialize)]
struct EpisodeDetails {
    episode_number: u16,
    name: Option<String>,
    overview: Option<String>,
    runtime: Option<u16>,
    air_date: Option<String>,
    still_path: Option<String>,
}

#[derive(Deserialize)]
struct SeasonDetails {
    name: Option<String>,
    overview: Option<String>,
    poster_path: Option<String>,
    #[serde(default)]
    episodes: Vec<EpisodeDetails>,
}

fn year(date: &Option<String>) -> Option<u16> {
    date.as_deref()
        .and_then(|d| d.get(..4))
        .and_then(|y| y.parse().ok())
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn media_type(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Movie => "movie",
        _ => "tv",
    }
}

impl TmdbProvider {
    /// `settings` is a live view of the settings (hot reload).
    pub fn new(settings: Arc<dyn SettingsView>, base_url: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("Kinovna/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest client");
        Self {
            http,
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            image_base: DEFAULT_IMAGE_BASE.to_owned(),
            settings,
            next_slot: Mutex::new(Instant::now()),
        }
    }

    /// Base URL of images (tests).
    pub fn with_image_base(mut self, image_base: impl Into<String>) -> Self {
        self.image_base = image_base.into().trim_end_matches('/').to_owned();
        self
    }

    fn token(settings: &dyn SettingsView) -> ExtResult<String> {
        settings
            .get_str(keys::TMDB_TOKEN)
            .filter(|t| !t.trim().is_empty())
            .ok_or_else(|| ExtError::NotConfigured("TMDB token is not set".into()))
    }

    fn image_url(&self, path: &str) -> String {
        format!("{}{path}", self.image_base)
    }

    /// Waits for a free slot according to the request limit.
    async fn throttle(&self) {
        let wait_until = {
            let mut next = self.next_slot.lock().await;
            let slot = (*next).max(Instant::now());
            *next = slot + MIN_INTERVAL;
            slot
        };
        tokio::time::sleep_until(wait_until).await;
    }

    async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, String)]) -> ExtResult<T> {
        let token = Self::token(self.settings.as_ref())?;
        let url = format!("{}/3{path}", self.base_url);
        let mut attempt = 0;
        loop {
            self.throttle().await;
            let res = self
                .http
                .get(&url)
                .bearer_auth(token.trim())
                .query(query)
                .send()
                .await;
            let retry_after = match res {
                Ok(res) if res.status().is_success() => {
                    return res.json().await.map_err(|_| {
                        ExtError::Unavailable("TMDB returned an invalid response".into())
                    });
                }
                Ok(res) if res.status().as_u16() == 404 => return Err(ExtError::NotFound),
                Ok(res) if res.status().as_u16() == 401 => {
                    return Err(ExtError::Unauthorized("TMDB token is invalid".into()));
                }
                Ok(res) if res.status().as_u16() == 429 || res.status().is_server_error() => {
                    if attempt >= MAX_RETRIES {
                        return Err(ExtError::Unavailable(format!(
                            "TMDB returned HTTP {}",
                            res.status().as_u16()
                        )));
                    }
                    res.headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|v| v.parse::<u64>().ok())
                        .map(Duration::from_secs)
                }
                Ok(res) => {
                    return Err(ExtError::Unavailable(format!(
                        "TMDB returned HTTP {}",
                        res.status().as_u16()
                    )));
                }
                Err(err) => {
                    if attempt >= MAX_RETRIES {
                        return Err(ExtError::Unavailable(format!(
                            "TMDB is unavailable: {}",
                            describe(&err)
                        )));
                    }
                    None
                }
            };
            let backoff = Duration::from_millis(500 * 2u64.pow(attempt));
            tokio::time::sleep(retry_after.unwrap_or(backoff).min(Duration::from_secs(30))).await;
            attempt += 1;
        }
    }

    fn fallback_lang(&self, lang: &Lang) -> Option<Lang> {
        self.settings
            .get_str(keys::TMDB_FALLBACK_LANGUAGE)
            .filter(|f| f != lang.as_str() && !f.is_empty())
            .map(Lang)
    }

    fn lang_query(lang: &Lang) -> (&'static str, String) {
        ("language", lang.as_str().to_owned())
    }

    fn image_refs(&self, images: &Images) -> Vec<ImageRef> {
        let mut out = Vec::new();
        for (kind, list) in [
            (ImageKind::Poster, &images.posters),
            (ImageKind::Backdrop, &images.backdrops),
            (ImageKind::Logo, &images.logos),
        ] {
            out.extend(list.iter().map(|f| ImageRef {
                kind,
                url: self.image_url(&f.file_path),
                width: f.width,
                height: f.height,
                lang: f.iso_639_1.clone().map(Lang),
            }));
        }
        out
    }

    async fn details(&self, id: &ExternalId, lang: &Lang) -> ExtResult<Details> {
        let path = format!("/{}/{}", media_type(id.kind), id.id);
        let short = lang.as_str().split('-').next().unwrap_or("en").to_owned();
        self.get(
            &path,
            &[
                Self::lang_query(lang),
                (
                    "append_to_response",
                    if id.kind == ItemKind::Movie {
                        "images,external_ids,release_dates,credits,keywords".into()
                    } else {
                        "images,external_ids,content_ratings,aggregate_credits,keywords".into()
                    },
                ),
                ("include_image_language", format!("{short},en,null")),
            ],
        )
        .await
    }

    async fn season(&self, tv_id: &str, number: u16, lang: &Lang) -> ExtResult<SeasonDetails> {
        self.get(
            &format!("/tv/{tv_id}/season/{number}"),
            &[Self::lang_query(lang)],
        )
        .await
    }

    /// Title detail; an empty title or description is filled in from `fallback`.
    async fn fetch_with(
        &self,
        id: &ExternalId,
        lang: &Lang,
        fallback: Option<Lang>,
    ) -> ExtResult<ItemMetadata> {
        let primary = self.details(id, lang).await?;
        let needs_fallback = non_empty(primary.title.clone()).is_none()
            || non_empty(primary.overview.clone()).is_none();
        let secondary = match &fallback {
            Some(f) if needs_fallback => self.details(id, f).await.ok(),
            _ => None,
        };
        let pick = |a: Option<String>, b: Option<String>| non_empty(a).or_else(|| non_empty(b));
        let mut seasons = Vec::new();
        if id.kind != ItemKind::Movie {
            for s in &primary.seasons {
                seasons.push(
                    self.season_metadata(&id.id, s.season_number, lang, fallback.as_ref())
                        .await?,
                );
            }
        }
        Ok(ItemMetadata {
            external_id: id.clone(),
            kind: if id.kind == ItemKind::Movie {
                ItemKind::Movie
            } else {
                ItemKind::Series
            },
            title: pick(
                primary.title.clone(),
                secondary.as_ref().and_then(|s| s.title.clone()),
            )
            .or_else(|| non_empty(primary.original_title.clone()))
            .unwrap_or_default(),
            original_title: non_empty(primary.original_title.clone()),
            year: year(&primary.release_date),
            overview: pick(
                primary.overview.clone(),
                secondary.as_ref().and_then(|s| s.overview.clone()),
            ),
            runtime_minutes: primary
                .runtime
                .or_else(|| primary.episode_run_time.first().copied()),
            genres: primary.genre_names(),
            other_ids: primary
                .external_ids
                .imdb_id
                .clone()
                .filter(|i| !i.is_empty())
                .map(|imdb| ExternalId {
                    provider: "imdb".into(),
                    kind: id.kind,
                    id: imdb,
                })
                .into_iter()
                .collect(),
            seasons,
            age_rating: primary.age_rating(),
            adult: primary.is_adult(),
            rating: primary.rating().map(|r| r.0),
            rating_votes: primary.rating().map(|r| r.1),
            credits: self.credits(&primary),
        })
    }

    fn credit_person(&self, p: &PersonRef) -> CreditPerson {
        CreditPerson {
            id: p.id.to_string(),
            name: p.name.clone(),
            profile_url: p.profile_path.as_deref().map(|path| self.image_url(path)),
        }
    }

    /// Cast (most important roles) and creators (selected jobs) from the title detail.
    fn credits(&self, d: &Details) -> Vec<Credit> {
        let mut out = Vec::new();
        let cast = |person: &PersonRef, character: Option<String>, order: usize| Credit {
            person: self.credit_person(person),
            kind: CreditKind::Cast,
            character: non_empty(character),
            job: None,
            order: order as u16,
        };
        let crew = |person: &PersonRef, job: &str, order: usize| Credit {
            person: self.credit_person(person),
            kind: CreditKind::Crew,
            character: None,
            job: Some(job.to_owned()),
            order: order as u16,
        };
        if let Some(c) = &d.credits {
            let mut actors: Vec<&MovieCast> = c.cast.iter().collect();
            actors.sort_by_key(|a| a.order);
            for (i, a) in actors.into_iter().take(MAX_CAST).enumerate() {
                out.push(cast(&a.person, a.character.clone(), i));
            }
            let mut order = 0;
            for (job, limit) in CREW_JOBS {
                for m in c.crew.iter().filter(|m| m.job == *job).take(*limit) {
                    out.push(crew(&m.person, job, order));
                    order += 1;
                }
            }
        }
        if let Some(c) = &d.aggregate_credits {
            let mut actors: Vec<&TvCast> = c.cast.iter().collect();
            actors.sort_by_key(|a| a.order);
            for (i, a) in actors.into_iter().take(MAX_CAST).enumerate() {
                // an actor main role = the one with the most episodes
                let role = a
                    .roles
                    .iter()
                    .max_by_key(|r| r.episode_count)
                    .and_then(|r| r.character.clone());
                out.push(cast(&a.person, role, i));
            }
            let mut order = 0;
            for p in &d.created_by {
                out.push(crew(p, "Creator", order));
                order += 1;
            }
            for (job, limit) in CREW_JOBS {
                // for a series by the number of episodes in which the person did the job
                let mut people: Vec<(&TvCrew, u32)> = c
                    .crew
                    .iter()
                    .filter_map(|m| {
                        m.jobs
                            .iter()
                            .find(|j| j.job == *job)
                            .map(|j| (m, j.episode_count))
                    })
                    .collect();
                people.sort_by_key(|p| std::cmp::Reverse(p.1));
                for (m, _) in people.into_iter().take(*limit) {
                    out.push(crew(&m.person, job, order));
                    order += 1;
                }
            }
        }
        out
    }

    async fn season_metadata(
        &self,
        tv_id: &str,
        number: u16,
        lang: &Lang,
        fallback: Option<&Lang>,
    ) -> ExtResult<SeasonMetadata> {
        let primary = self.season(tv_id, number, lang).await?;
        let needs_fallback = primary.episodes.iter().any(|e| {
            non_empty(e.name.clone()).is_none() || non_empty(e.overview.clone()).is_none()
        });
        let secondary = match fallback {
            Some(f) if needs_fallback => self.season(tv_id, number, f).await.ok(),
            _ => None,
        };
        let episodes = primary
            .episodes
            .into_iter()
            .map(|e| {
                let alt = secondary.as_ref().and_then(|s| {
                    s.episodes
                        .iter()
                        .find(|x| x.episode_number == e.episode_number)
                });
                EpisodeMetadata {
                    season_number: number,
                    episode_number: e.episode_number,
                    title: non_empty(e.name)
                        .or_else(|| alt.and_then(|a| non_empty(a.name.clone())))
                        .unwrap_or_else(|| format!("Episode {}", e.episode_number)),
                    overview: non_empty(e.overview)
                        .or_else(|| alt.and_then(|a| non_empty(a.overview.clone()))),
                    runtime_minutes: e.runtime,
                    air_date: e.air_date,
                    still_url: e.still_path.map(|p| self.image_url(&p)),
                }
            })
            .collect();
        Ok(SeasonMetadata {
            season_number: number,
            title: non_empty(primary.name).unwrap_or_else(|| format!("Season {number}")),
            overview: non_empty(primary.overview),
            poster_url: primary.poster_path.map(|p| self.image_url(&p)),
            episodes,
        })
    }
}

#[async_trait]
impl MetadataProvider for TmdbProvider {
    fn id(&self) -> &str {
        PROVIDER_ID
    }

    fn supports(&self) -> &[ItemKind] {
        &[
            ItemKind::Movie,
            ItemKind::Series,
            ItemKind::Season,
            ItemKind::Episode,
        ]
    }

    fn per_language(&self) -> bool {
        true
    }

    async fn search(&self, q: &SearchQuery) -> ExtResult<Vec<MetadataCandidate>> {
        let kind = match q.kind {
            ItemKind::Movie => ItemKind::Movie,
            _ => ItemKind::Series,
        };
        let mut query = vec![
            ("query", q.query.clone()),
            Self::lang_query(&q.lang),
            ("include_adult", "false".into()),
        ];
        if let Some(year) = q.year {
            let key = if kind == ItemKind::Movie {
                "year"
            } else {
                "first_air_date_year"
            };
            query.push((key, year.to_string()));
        }
        let page: Page<SearchResult> = self
            .get(&format!("/search/{}", media_type(kind)), &query)
            .await?;
        Ok(page
            .results
            .into_iter()
            .map(|r| MetadataCandidate {
                external_id: ExternalId {
                    provider: PROVIDER_ID.into(),
                    kind,
                    id: r.id.to_string(),
                },
                year: year(&r.release_date),
                title: non_empty(r.title.clone())
                    .or_else(|| non_empty(r.original_title.clone()))
                    .unwrap_or_default(),
                original_title: non_empty(r.original_title),
                overview: non_empty(r.overview),
                poster_url: r.poster_path.map(|p| self.image_url(&p)),
            })
            .collect())
    }

    async fn fetch(&self, id: &ExternalId, lang: &Lang) -> ExtResult<ItemMetadata> {
        self.fetch_with(id, lang, self.fallback_lang(lang)).await
    }

    async fn fetch_exact(&self, id: &ExternalId, lang: &Lang) -> ExtResult<ItemMetadata> {
        self.fetch_with(id, lang, None).await
    }

    async fn images(&self, id: &ExternalId) -> ExtResult<Vec<ImageRef>> {
        let lang = Lang(
            self.settings
                .get_str(keys::TMDB_LANGUAGE)
                .unwrap_or_else(|| "cs-CZ".into()),
        );
        let details = self.details(id, &lang).await?;
        let mut refs = self.image_refs(&details.images);
        // images came only in the server language, English and without a language: if the poster or
        // backdrop is missing (a Slovak movie with a Slovak poster), all title images, the original language
        // of the title first (the core then picks server language → English → no language → first other)
        let missing = |refs: &[ImageRef], kind: ImageKind| !refs.iter().any(|r| r.kind == kind);
        if missing(&refs, ImageKind::Poster) || missing(&refs, ImageKind::Backdrop) {
            let path = format!("/{}/{}/images", media_type(id.kind), id.id);
            if let Ok(all) = self.get::<Images>(&path, &[]).await {
                let original = details.original_language.as_deref();
                let mut extra: Vec<ImageRef> = self
                    .image_refs(&all)
                    .into_iter()
                    .filter(|r| missing(&refs, r.kind))
                    .collect();
                extra.sort_by_key(|r| r.lang.as_ref().map(|l| l.as_str()) != original);
                refs.extend(extra);
            }
        }
        // last fallback: the title main image on TMDB
        for (kind, path) in [
            (ImageKind::Poster, &details.poster_path),
            (ImageKind::Backdrop, &details.backdrop_path),
        ] {
            if let Some(path) = path
                && missing(&refs, kind)
            {
                refs.push(ImageRef {
                    kind,
                    url: self.image_url(path),
                    width: None,
                    height: None,
                    lang: None,
                });
            }
        }
        Ok(refs)
    }

    async fn person(&self, id: &str, lang: &Lang) -> ExtResult<PersonMetadata> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(ExtError::Invalid("invalid TMDB person id".into()));
        }
        let path = format!("/person/{id}");
        let mut p: PersonDetails = self.get(&path, &[Self::lang_query(lang)]).await?;
        // biography missing in the language: fallback language (e.g. English)
        if non_empty(p.biography.clone()).is_none()
            && let Some(fallback) = self.fallback_lang(lang)
            && let Ok(other) = self
                .get::<PersonDetails>(&path, &[Self::lang_query(&fallback)])
                .await
        {
            p.biography = other.biography;
        }
        Ok(PersonMetadata {
            id: p.id.to_string(),
            name: p.name,
            biography: non_empty(p.biography),
            birthday: non_empty(p.birthday),
            deathday: non_empty(p.deathday),
            place_of_birth: non_empty(p.place_of_birth),
            known_for: non_empty(p.known_for_department),
            profile_url: p.profile_path.as_deref().map(|path| self.image_url(path)),
            imdb_id: non_empty(p.imdb_id),
        })
    }

    async fn check(&self, settings: &dyn SettingsView) -> ExtResult<String> {
        let token = Self::token(settings)?;
        let res = self
            .http
            .get(format!("{}/3/authentication", self.base_url))
            .bearer_auth(token.trim())
            .send()
            .await
            .map_err(|e| ExtError::Unavailable(format!("TMDB is unavailable: {}", describe(&e))))?;
        match res.status().as_u16() {
            200 => Ok("The token works.".into()),
            401 => Err(ExtError::Unauthorized("TMDB token is invalid".into())),
            status => Err(ExtError::Unavailable(format!(
                "TMDB returned HTTP {status}"
            ))),
        }
    }
}

/// Description of a network error without the URL and request details.
fn describe(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "timed out"
    } else if err.is_connect() {
        "cannot connect"
    } else {
        "connection error"
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod age_tests {
    use super::*;

    #[test]
    fn certifications_to_age() {
        assert_eq!(certification_age("CZ", "12"), Some(12));
        assert_eq!(certification_age("DE", "FSK 16"), Some(16));
        assert_eq!(certification_age("US", "PG-13"), Some(13));
        assert_eq!(certification_age("US", "TV-MA"), Some(17));
        assert_eq!(certification_age("GB", "12A"), Some(12));
        assert_eq!(certification_age("GB", "U"), Some(0));
        assert_eq!(certification_age("US", "NR"), None);
        assert_eq!(certification_age("CZ", ""), None);
    }

    #[test]
    fn first_country_with_rating_wins() {
        let details: Details = serde_json::from_value(serde_json::json!({
            "title": "X",
            "release_dates": { "results": [
                { "iso_3166_1": "US", "release_dates": [{ "certification": "R" }] },
                { "iso_3166_1": "CZ", "release_dates": [{ "certification": "" }, { "certification": "15" }] }
            ] }
        }))
        .unwrap();
        assert_eq!(details.age_rating(), Some(15));
        let show: Details = serde_json::from_value(serde_json::json!({
            "name": "Y",
            "content_ratings": { "results": [{ "iso_3166_1": "US", "rating": "TV-14" }] }
        }))
        .unwrap();
        assert_eq!(show.age_rating(), Some(14));
    }

    #[test]
    fn rating_needs_votes() {
        let rated: Details = serde_json::from_value(
            serde_json::json!({ "vote_average": 7.834, "vote_count": 1200 }),
        )
        .unwrap();
        assert_eq!(rated.rating(), Some((7.8, 1200)));
        let none: Details =
            serde_json::from_value(serde_json::json!({ "vote_average": 0.0, "vote_count": 0 }))
                .unwrap();
        assert_eq!(none.rating(), None);
    }
}
