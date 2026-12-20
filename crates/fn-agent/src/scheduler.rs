//! Background scheduler & `foldernote://` URL dispatcher (Features 13, 30, 33, 40).

use std::fs;
use std::path::Path;

pub const MAX_BACKUPS_KEPT: usize = 14;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLinkAction {
    Edit { path: String },
    Search { query: String },
    Open { uid: String },
}

/// Parses `foldernote://edit?path=...`, `foldernote://search?q=...`, `foldernote://open?uid=...`.
pub fn parse_url_scheme(raw: &str) -> Option<DeepLinkAction> {
    let rest = raw.strip_prefix("foldernote://")?;
    let (route, query) = rest.split_once('?')?;
    let val = query
        .split('&')
        .find_map(|pair| {
            let (k, v) = pair.split_once('=')?;
            match (route, k) {
                ("edit", "path") | ("search", "q") | ("open", "uid") => Some(v.to_string()),
                _ => None,
            }
        })?;
    match route {
        "edit" => Some(DeepLinkAction::Edit { path: val }),
        "search" => Some(DeepLinkAction::Search { query: val }),
        "open" => Some(DeepLinkAction::Open { uid: val }),
        _ => None,
    }
}

/// Prunes old daily backup snapshots so at most `MAX_BACKUPS_KEPT` (14) remain.
pub fn prune_old_backups(backup_dir: &Path) {
    let Ok(entries) = fs::read_dir(backup_dir) else {
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("db"))
        .collect();
    files.sort_by_key(|e| e.file_name());
    if files.len() > MAX_BACKUPS_KEPT {
        for old in &files[..files.len() - MAX_BACKUPS_KEPT] {
            let _ = fs::remove_file(old.path());
        }
    }
}
