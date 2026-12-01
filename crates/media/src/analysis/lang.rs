//! Normalization of language codes to ISO 639-2/B (`cs` → `cze`, `ces` → `cze`).

/// ISO 639-1 → ISO 639-2/B.
const TWO_LETTER: &[(&str, &str)] = &[
    ("ar", "ara"),
    ("be", "bel"),
    ("bg", "bul"),
    ("ca", "cat"),
    ("cs", "cze"),
    ("cy", "wel"),
    ("da", "dan"),
    ("de", "ger"),
    ("el", "gre"),
    ("en", "eng"),
    ("es", "spa"),
    ("et", "est"),
    ("eu", "baq"),
    ("fa", "per"),
    ("fi", "fin"),
    ("fr", "fre"),
    ("ga", "gle"),
    ("gl", "glg"),
    ("he", "heb"),
    ("hi", "hin"),
    ("hr", "hrv"),
    ("hu", "hun"),
    ("hy", "arm"),
    ("id", "ind"),
    ("is", "ice"),
    ("it", "ita"),
    ("ja", "jpn"),
    ("ka", "geo"),
    ("ko", "kor"),
    ("lt", "lit"),
    ("lv", "lav"),
    ("mk", "mac"),
    ("ms", "may"),
    ("nb", "nob"),
    ("nl", "dut"),
    ("nn", "nno"),
    ("no", "nor"),
    ("pl", "pol"),
    ("pt", "por"),
    ("ro", "rum"),
    ("ru", "rus"),
    ("sk", "slo"),
    ("sl", "slv"),
    ("sq", "alb"),
    ("sr", "srp"),
    ("sv", "swe"),
    ("ta", "tam"),
    ("th", "tha"),
    ("tr", "tur"),
    ("uk", "ukr"),
    ("ur", "urd"),
    ("vi", "vie"),
    ("zh", "chi"),
    // common tagging mistake
    ("cz", "cze"),
];

/// ISO 639-2/T → ISO 639-2/B.
const TERMINOLOGIC: &[(&str, &str)] = &[
    ("bod", "tib"),
    ("ces", "cze"),
    ("cym", "wel"),
    ("deu", "ger"),
    ("ell", "gre"),
    ("eus", "baq"),
    ("fas", "per"),
    ("fra", "fre"),
    ("hye", "arm"),
    ("isl", "ice"),
    ("kat", "geo"),
    ("mkd", "mac"),
    ("msa", "may"),
    ("mya", "bur"),
    ("nld", "dut"),
    ("ron", "rum"),
    ("slk", "slo"),
    ("sqi", "alb"),
    ("zho", "chi"),
];

/// Codes with no language information.
const UNDEFINED: &[&str] = &["und", "zxx", "mis", "qaa"];

/// Normalizes a language code. `und`, empty and unknown form → `None`.
pub fn normalize(code: &str) -> Option<String> {
    // "en-US", "cs_CZ" → first part
    let code = code.trim().split(['-', '_']).next()?.to_ascii_lowercase();
    if !code.chars().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let lookup = |table: &[(&str, &str)]| {
        table
            .iter()
            .find(|(k, _)| *k == code)
            .map(|(_, v)| (*v).to_owned())
    };
    match code.len() {
        2 => lookup(TWO_LETTER),
        3 if UNDEFINED.contains(&code.as_str()) => None,
        3 => Some(lookup(TERMINOLOGIC).unwrap_or(code)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::normalize;

    #[test]
    fn normalizes_codes() {
        let cases = [
            ("cs", Some("cze")),
            ("CS", Some("cze")),
            ("ces", Some("cze")),
            ("cze", Some("cze")),
            ("cz", Some("cze")),
            ("en-US", Some("eng")),
            ("deu", Some("ger")),
            ("slk", Some("slo")),
            ("und", None),
            ("", None),
            ("xx", None),
            ("english", None),
        ];
        for (input, expected) in cases {
            assert_eq!(normalize(input).as_deref(), expected, "{input}");
        }
    }
}
