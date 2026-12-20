//! Path safety helpers shared by IPC handlers, sync restore and sidecar writes.
//!
//! FolderNote deliberately never writes outside a folder the user picked. These
//! helpers reject traversal (`..`), NUL bytes, over-long paths, and relative
//! inputs from the frontend or IPC before any filesystem call is made.

use crate::CoreError;
use std::path::{Component, Path, PathBuf};

/// Maximum accepted path length (bytes) for user-supplied paths.
pub const MAX_PATH_LEN: usize = 4096;

/// Validates a folder path supplied by the UI / IPC layer.
///
/// Rules:
/// - must be non-empty and at most [`MAX_PATH_LEN`] bytes;
/// - must not contain NUL;
/// - must be absolute (POSIX `/...`, Windows drive `C:\...` or UNC);
/// - must not contain `..` components.
pub fn validate_user_path(raw: &str) -> Result<PathBuf, CoreError> {
    if raw.is_empty() || raw.len() > MAX_PATH_LEN {
        return Err(CoreError::UnsafePath("empty or over-long path".into()));
    }
    if raw.contains('\0') {
        return Err(CoreError::UnsafePath("NUL byte in path".into()));
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(CoreError::UnsafePath(format!(
            "path must be absolute: {raw}"
        )));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(CoreError::UnsafePath(format!(
            "path traversal component is not allowed: {raw}"
        )));
    }
    Ok(path.to_path_buf())
}

/// Joins `relative` under `base`, rejecting absolute paths and `..`.
pub fn safe_join(base: &Path, relative: &str) -> Result<PathBuf, CoreError> {
    if relative.contains('\0') {
        return Err(CoreError::UnsafePath("NUL byte in path".into()));
    }
    let rel = Path::new(relative);
    if rel.is_absolute() {
        return Err(CoreError::UnsafePath(format!(
            "absolute path not allowed: {relative}"
        )));
    }
    let mut out = base.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => out.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::UnsafePath(format!(
                    "path traversal not allowed: {relative}"
                )));
            }
        }
    }
    Ok(out)
}

/// Returns true when `candidate` is `base` itself or lives underneath it.
/// Both paths should already exist for the canonical check to be meaningful.
pub fn is_within(base: &Path, candidate: &Path) -> bool {
    match (base.canonicalize(), candidate.canonicalize()) {
        (Ok(b), Ok(c)) => c.starts_with(&b),
        _ => false,
    }
}

/// Makes a user-provided filename safe for a single directory entry.
pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0'..='\u{1f}' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned
        .trim()
        .trim_start_matches(['.', '_'])
        .trim_end_matches('.');
    if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed.chars().take(200).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_relative_and_traversal_paths() {
        assert!(validate_user_path("relative/path").is_err());
        assert!(validate_user_path("").is_err());
        assert!(validate_user_path("/tmp/../etc/passwd").is_err());
        assert!(validate_user_path("/tmp/a\0b").is_err());
        assert!(validate_user_path("/tmp/ok").is_ok());
    }

    #[test]
    fn safe_join_blocks_escape_attempts() {
        let base = Path::new("/tmp/foldernote-base");
        assert_eq!(
            safe_join(base, "sub/dir/note.md").unwrap(),
            base.join("sub/dir/note.md")
        );
        assert!(safe_join(base, "../etc/passwd").is_err());
        assert!(safe_join(base, "/etc/passwd").is_err());
        assert!(safe_join(base, "a/../../b").is_err());
        assert_eq!(safe_join(base, "./a").unwrap(), base.join("a"));
    }

    #[test]
    fn symlink_escape_is_not_within_base() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let inside_file = base.join("ok.md");
        let outside_file = outside.join("secret.md");
        std::fs::write(&inside_file, "ok").unwrap();
        std::fs::write(&outside_file, "secret").unwrap();
        assert!(is_within(&base, &inside_file));
        #[cfg(unix)]
        {
            let link = base.join("escape.md");
            std::os::unix::fs::symlink(&outside_file, &link).unwrap();
            // Canonicalisation resolves the symlink, so the escape is rejected.
            assert!(!is_within(&base, &link));
            let dir_link = base.join("escape-dir");
            std::os::unix::fs::symlink(&outside, &dir_link).unwrap();
            assert!(!is_within(&base, &dir_link.join("secret.md")));
        }
    }

    #[test]
    fn filename_sanitization() {
        assert_eq!(sanitize_filename("../../evil"), "evil");
        assert_eq!(sanitize_filename("a/b\\c:d"), "a_b_c_d");
        assert_eq!(sanitize_filename("..."), "untitled");
        assert_eq!(sanitize_filename(""), "untitled");
    }
}
