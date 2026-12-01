//! Interface and metadata languages (en, cs, sk) and the fallback order when a text is missing.

/// Supported languages: the interface code and the corresponding TMDB language.
pub const LANGUAGES: &[(&str, &str)] = &[("en", "en-US"), ("cs", "cs-CZ"), ("sk", "sk-SK")];

pub fn is_supported(code: &str) -> bool {
    LANGUAGES.iter().any(|(c, _)| *c == code)
}

/// TMDB language (`cs-CZ`) for an interface code (`cs`).
pub fn tmdb_language(code: &str) -> Option<&'static str> {
    LANGUAGES.iter().find(|(c, _)| *c == code).map(|(_, t)| *t)
}

/// Interface code from a TMDB or BCP 47 language (`cs-CZ` → `cs`).
pub fn short_code(lang: &str) -> String {
    lang.split(['-', '_'])
        .next()
        .unwrap_or(lang)
        .to_ascii_lowercase()
}

/// Track language code (ISO 639-2/B, as stored by the analysis) for an interface code.
pub fn iso639_2(code: &str) -> Option<&'static str> {
    match code {
        "en" => Some("eng"),
        "cs" => Some("cze"),
        "sk" => Some("slo"),
        _ => None,
    }
}

/// Order of languages the text is taken from: Czech is the closest to Slovak, then English.
pub fn fallback_chain(code: &str) -> Vec<&'static str> {
    match code {
        "sk" => vec!["sk", "cs", "en"],
        "cs" => vec!["cs", "en"],
        _ => vec!["en"],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chains_and_codes() {
        assert_eq!(fallback_chain("sk"), ["sk", "cs", "en"]);
        assert_eq!(fallback_chain("cs"), ["cs", "en"]);
        assert_eq!(fallback_chain("de"), ["en"]);
        assert_eq!(short_code("cs-CZ"), "cs");
        assert_eq!(tmdb_language("sk"), Some("sk-SK"));
        assert!(is_supported("en") && !is_supported("de"));
    }
}
