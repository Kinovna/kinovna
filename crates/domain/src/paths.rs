//! Path safety (server specification 5.4). Every access to a local file goes through
//! the function [`resolve_in_root`]. The API never accepts an absolute path from the client, always
//! the pair `root_id` + `rel_path`.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PathError {
    #[error("invalid relative path")]
    Invalid,
    #[error("file does not exist")]
    NotFound,
    #[error("path leads outside the storage root")]
    OutsideRoot,
    #[error("storage root is not available")]
    RootUnavailable,
}

/// Splits `rel_path` into safe segments. The separator is `/`.
/// Rejects absolute paths, `..`, NUL, backslashes and drive designators.
pub fn split_rel_path(rel_path: &str) -> Result<Vec<&str>, PathError> {
    if rel_path.contains('\0') || rel_path.contains('\\') || rel_path.starts_with('/') {
        return Err(PathError::Invalid);
    }
    let mut parts = Vec::new();
    for part in rel_path.split('/') {
        match part {
            "" | "." => continue,
            ".." => return Err(PathError::Invalid),
            p if p.contains(':') && cfg!(windows) => return Err(PathError::Invalid),
            p => parts.push(p),
        }
    }
    Ok(parts)
}

/// Safely joins a root and a relative path. The result after resolving symlinks must lie
/// in the root (symlinks pointing out are rejected, symlinks pointing in are allowed).
pub fn resolve_in_root(root: &Path, rel_path: &str) -> Result<PathBuf, PathError> {
    let parts = split_rel_path(rel_path)?;
    let root = root
        .canonicalize()
        .map_err(|_| PathError::RootUnavailable)?;
    let mut joined = root.clone();
    for part in parts {
        let component = Path::new(part);
        // A segment must be a single normal component (no drive prefix, root, etc.).
        if !matches!(
            component.components().collect::<Vec<_>>().as_slice(),
            [Component::Normal(_)]
        ) {
            return Err(PathError::Invalid);
        }
        joined.push(component);
    }
    let canonical = joined.canonicalize().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => PathError::NotFound,
        _ => PathError::NotFound,
    })?;
    if !canonical.starts_with(&root) {
        return Err(PathError::OutsideRoot);
    }
    Ok(canonical)
}

/// System or hidden folder or file that the scan and change watching always skip:
/// hidden (`.Trash`), Windows (`$RECYCLE.BIN`), Synology (`#recycle`, `#snapshot`, `@eaDir`)
/// and `lost+found`.
pub fn is_system_name(name: &str) -> bool {
    name.starts_with(['.', '$', '#', '@']) || name == "lost+found"
}

/// Normalizes a folder to skip, entered by the user, to a relative path (`Temp`, `Movies/Extras`):
/// without slashes at the ends, without `.` and `..`. `None` = invalid.
pub fn normalize_excluded(path: &str) -> Option<String> {
    let parts: Vec<&str> = path
        .trim()
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() || parts.iter().any(|p| *p == "." || *p == "..") {
        return None;
    }
    Some(parts.join("/"))
}

/// Does the relative path lie in a skipped folder of the root (or is it one) or in a system folder?
pub fn is_excluded(rel_path: &str, excluded: &[String]) -> bool {
    rel_path.split('/').any(is_system_name)
        || excluded.iter().any(|dir| {
            rel_path == dir
                || rel_path
                    .strip_prefix(dir.as_str())
                    .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// Relative file path against the root with the `/` separator (for storing in the DB).
pub fn to_rel_path(root: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    let parts: Option<Vec<&str>> = rel
        .components()
        .map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    Some(parts?.join("/"))
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum RootPathError {
    #[error("path must be absolute")]
    NotAbsolute,
    #[error("directory does not exist")]
    NotFound,
    #[error("path is not under the allowed storage base")]
    OutsideBase,
    #[error("path is not a directory")]
    NotDirectory,
    #[error("server has no permission to read the directory")]
    NotReadable,
}

/// Validates the storage root directory: it exists, is readable and, after resolving symlinks, lies
/// under `media_base`. Returns the canonical path.
pub fn validate_root_dir(media_base: &Path, path: &Path) -> Result<PathBuf, RootPathError> {
    if !path.is_absolute() {
        return Err(RootPathError::NotAbsolute);
    }
    let base = media_base
        .canonicalize()
        .map_err(|_| RootPathError::OutsideBase)?;
    let canonical = path.canonicalize().map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => RootPathError::NotReadable,
        _ => RootPathError::NotFound,
    })?;
    if !canonical.starts_with(&base) {
        return Err(RootPathError::OutsideBase);
    }
    if !canonical.is_dir() {
        return Err(RootPathError::NotDirectory);
    }
    std::fs::read_dir(&canonical).map_err(|_| RootPathError::NotReadable)?;
    Ok(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("Filmy").join("Duna (2021) – 4K");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Duna 2021 2160p.mkv"), b"x").unwrap();
        std::fs::write(root.path().join("Příliš žluťoučký kůň.mkv"), b"x").unwrap();
        root
    }

    #[test]
    fn resolves_files_with_spaces_and_unicode() {
        let root = tree();
        let p = resolve_in_root(root.path(), "Filmy/Duna (2021) – 4K/Duna 2021 2160p.mkv").unwrap();
        assert!(p.ends_with("Duna 2021 2160p.mkv"));
        assert!(resolve_in_root(root.path(), "Příliš žluťoučký kůň.mkv").is_ok());
        assert!(resolve_in_root(root.path(), "./Filmy//").is_ok());
        let canonical_root = root.path().canonicalize().unwrap();
        assert_eq!(
            to_rel_path(&canonical_root, &p).as_deref(),
            Some("Filmy/Duna (2021) – 4K/Duna 2021 2160p.mkv")
        );
    }

    #[test]
    fn rejects_traversal_and_absolute_paths() {
        let root = tree();
        for bad in [
            "../x",
            "Filmy/../../etc/passwd",
            "/etc/passwd",
            "Filmy\\..\\x",
            "a\0b",
        ] {
            assert_eq!(
                resolve_in_root(root.path(), bad),
                Err(PathError::Invalid),
                "{bad}"
            );
        }
        #[cfg(windows)]
        assert_eq!(
            resolve_in_root(root.path(), "C:/Windows"),
            Err(PathError::Invalid)
        );
    }

    #[test]
    fn missing_file_and_root() {
        let root = tree();
        assert_eq!(
            resolve_in_root(root.path(), "nic.mkv"),
            Err(PathError::NotFound)
        );
        assert_eq!(
            resolve_in_root(&root.path().join("neni"), "x"),
            Err(PathError::RootUnavailable)
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_out_are_rejected_and_in_are_allowed() {
        let root = tree();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("tajne.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("ven")).unwrap();
        std::os::unix::fs::symlink(root.path().join("Filmy"), root.path().join("odkaz")).unwrap();
        assert_eq!(
            resolve_in_root(root.path(), "ven/tajne.txt"),
            Err(PathError::OutsideRoot)
        );
        assert!(resolve_in_root(root.path(), "odkaz/Duna (2021) – 4K/Duna 2021 2160p.mkv").is_ok());
    }

    #[test]
    fn accepts_directory_under_base() {
        let base = tempfile::tempdir().unwrap();
        let movies = base.path().join("Filmy a seriály");
        std::fs::create_dir(&movies).unwrap();
        let resolved = validate_root_dir(base.path(), &movies).unwrap();
        assert!(resolved.ends_with("Filmy a seriály"));
    }

    #[test]
    fn rejects_paths_outside_base() {
        let base = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        assert_eq!(
            validate_root_dir(base.path(), other.path()),
            Err(RootPathError::OutsideBase)
        );
        let traversal = base.path().join("..");
        assert_eq!(
            validate_root_dir(base.path(), &traversal),
            Err(RootPathError::OutsideBase)
        );
    }

    #[test]
    fn rejects_missing_relative_and_files() {
        let base = tempfile::tempdir().unwrap();
        assert_eq!(
            validate_root_dir(base.path(), Path::new("Filmy")),
            Err(RootPathError::NotAbsolute)
        );
        assert_eq!(
            validate_root_dir(base.path(), &base.path().join("nic")),
            Err(RootPathError::NotFound)
        );
        let file = base.path().join("film.mkv");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(
            validate_root_dir(base.path(), &file),
            Err(RootPathError::NotDirectory)
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_out_of_base() {
        let base = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let link = base.path().join("ven");
        std::os::unix::fs::symlink(other.path(), &link).unwrap();
        assert_eq!(
            validate_root_dir(base.path(), &link),
            Err(RootPathError::OutsideBase)
        );
    }
}

#[cfg(test)]
mod excluded_tests {
    use super::{is_excluded, normalize_excluded};

    #[test]
    fn excluded_folders_and_system_folders() {
        let ex = vec!["Temp".to_owned(), "Movies/Extras".to_owned()];
        assert!(is_excluded("Temp/a.mkv", &ex));
        assert!(is_excluded("Temp", &ex));
        assert!(!is_excluded("Temporary/a.mkv", &ex));
        assert!(is_excluded("Movies/Extras/b.mkv", &ex));
        assert!(!is_excluded("Movies/Dune (2021)/Dune.mkv", &ex));
        assert!(is_excluded("#recycle/Movies/c.mkv", &[]));
        assert!(is_excluded("Shows/@eaDir/x.mkv", &[]));
        assert!(is_excluded("lost+found/x.mkv", &[]));
    }

    #[test]
    fn normalizes_user_input() {
        assert_eq!(normalize_excluded(" /Temp/ ").as_deref(), Some("Temp"));
        assert_eq!(
            normalize_excluded("Movies\\Extras").as_deref(),
            Some("Movies/Extras")
        );
        assert_eq!(normalize_excluded("../etc"), None);
        assert_eq!(normalize_excluded("  "), None);
    }
}
