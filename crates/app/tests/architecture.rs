//! Dependency check between crates:
//! the core must not depend on concrete extension implementations (`kinovna-builtin-*`),
//! (`kinovna-extensions` lives in the SDK repository and checks its own independence there.)
//! Implementations are wired together only in the binary (`crates/app`).

use std::path::Path;

const CORE: &[&str] = &[
    "api", "db", "domain", "jobs", "media", "metadata", "plugins",
];

fn workspace_deps(krate: &str) -> Vec<String> {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(krate)
        .join("Cargo.toml");
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|e| panic!("{}: {e}", manifest.display()));
    let mut in_deps = false;
    let mut deps = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            // dev-dependencies may use anything (tests), only normal dependencies are checked
            in_deps = line == "[dependencies]";
            continue;
        }
        if in_deps
            && let Some(name) = line
                .split(['.', '=', ' '])
                .next()
                .filter(|n| n.starts_with("kinovna-"))
        {
            deps.push(name.to_owned());
        }
    }
    deps
}

#[test]
fn core_does_not_depend_on_builtin_extensions() {
    for krate in CORE {
        for dep in workspace_deps(krate) {
            assert!(
                !dep.starts_with("kinovna-builtin-"),
                "kinovna-{krate} depends on {dep}"
            );
        }
    }
}
