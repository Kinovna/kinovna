//! Test suite of real names (`tests/fixtures/names.json`, server specification 5.7).

use kinovna_builtin_parser::parse_path;
use kinovna_extensions::types::ItemKind;
use serde_json::Value;

#[test]
fn fixtures() {
    let raw = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/names.json"
    ))
    .unwrap();
    let cases: Vec<Value> = serde_json::from_str(&raw).unwrap();
    assert!(cases.len() >= 40, "the set must have at least 40 examples");

    let mut failures = Vec::new();
    for case in &cases {
        let path = case["path"].as_str().unwrap();
        let expected = &case["expected"];
        let parsed = parse_path(path);
        let actual = serde_json::json!({
            "kind": match parsed.kind_hint {
                Some(ItemKind::Episode) => "episode",
                _ => "movie",
            },
            "title": parsed.title,
            "year": parsed.year,
            "season": parsed.season,
            "episode": parsed.episode,
            "episode_end": parsed.episode_end,
            "edition": parsed.edition,
            "resolution": parsed.resolution,
            "source_tags": parsed.source_tags,
        });
        for (field, value) in expected.as_object().unwrap() {
            if &actual[field] != value {
                failures.push(format!(
                    "{path}\n    {field}: expected {value}, got {}",
                    actual[field]
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} errors:\n  {}",
        failures.len(),
        failures.join("\n  ")
    );
}
