//! Folder stats worker, sidecar/native-compat mirrors, persistent volume UUID
//! helpers, and cross-volume move / orphan reconciliation helpers.

use fn_core::{
    is_excluded_path, may_mirror_externally, render_sidecar, should_skip_desktop_ini, NoteRecord,
    StatsCache, SIDECAR_FILENAME,
};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use walkdir::WalkDir;

#[derive(Debug, Error)]
pub enum WatchError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Computes live folder stats (item count, total bytes, newest mtime, top file types).
pub fn compute_folder_stats(
    folder_uid: &str,
    folder_path: &Path,
    extra_exclusions: &[String],
) -> StatsCache {
    let mut items = 0u64;
    let mut bytes = 0u64;
    let mut newest_mtime = 0i64;
    let mut ext_counts: HashMap<String, usize> = HashMap::new();

    for entry in WalkDir::new(folder_path)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.path() == folder_path || !is_excluded_path(e.path(), extra_exclusions))
        .filter_map(Result::ok)
    {
        if entry.path() == folder_path {
            continue;
        }
        items += 1;
        if let Ok(meta) = entry.metadata() {
            if meta.is_file() {
                bytes += meta.len();
                if let Some(ext) = entry.path().extension().and_then(|s| s.to_str()) {
                    *ext_counts.entry(ext.to_lowercase()).or_insert(0) += 1;
                }
            }
            if let Ok(mtime) = meta.modified() {
                if let Ok(secs) = mtime.duration_since(UNIX_EPOCH) {
                    newest_mtime = newest_mtime.max(secs.as_secs() as i64);
                }
            }
        }
    }

    let mut top: Vec<(String, usize)> = ext_counts.into_iter().collect();
    top.sort_by(|a, b| b.1.cmp(&a.1));
    let top_types = top
        .into_iter()
        .take(4)
        .map(|(ext, count)| format!(".{ext} ({count})"))
        .collect::<Vec<_>>()
        .join(", ");

    StatsCache {
        folder_uid: folder_uid.to_string(),
        items,
        bytes,
        newest_mtime,
        top_types,
        computed_at: now_unix(),
    }
}

/// Writes `.foldernote.md` sidecar if allowed by the privacy gate.
pub fn write_sidecar_mirror(
    folder_path: &Path,
    note: &NoteRecord,
    tags: &[String],
) -> Result<bool, WatchError> {
    let target = folder_path.join(SIDECAR_FILENAME);
    let Some(content) = render_sidecar(note, tags) else {
        if target.exists() {
            let _ = fs::remove_file(&target);
        }
        return Ok(false);
    };
    fs::write(target, content)?;
    Ok(true)
}

/// Writes Windows `desktop.ini` InfoTip tooltip, skipping `.git` repos, excluded
/// folders, and private notes.
pub fn write_windows_desktop_ini(
    folder_path: &Path,
    note: &NoteRecord,
    extra_exclusions: &[String],
) -> Result<bool, WatchError> {
    if !may_mirror_externally(note) || should_skip_desktop_ini(folder_path, extra_exclusions) {
        return Ok(false);
    }
    let ini_path = folder_path.join("desktop.ini");
    let info_tip = note.summary.replace(['\r', '\n'], " ");
    let body = format!("[.ShellClassInfo]\r\nInfoTip={info_tip}\r\n");
    fs::write(ini_path, body)?;
    // On Windows release build: set FILE_ATTRIBUTE_SYSTEM on `folder_path` and
    // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM on `desktop.ini`.
    Ok(true)
}

/// Builds the safe AppleScript snippet for mirroring a non-private summary to
/// macOS Finder Comments (Spotlight searchable without the app running).
pub fn macos_finder_comment_script(folder_path: &Path, note: &NoteRecord) -> Option<String> {
    if !may_mirror_externally(note) {
        return None;
    }
    let escaped_path = folder_path.to_string_lossy().replace('"', "\\\"");
    let escaped_summary = note.summary.replace(['\r', '\n'], " ").replace('"', "\\\"");
    Some(format!(
        "tell application \"Finder\" to set comment of (POSIX file \"{escaped_path}\" as alias) to \"{escaped_summary}\""
    ))
}

/// Returns a persistent volume UUID (macOS `getattrlist`/NSVolumeUUID, Windows volume GUID).
/// Phase 0/1 portable fallback returns `"vol-default"` on Linux CI.
pub fn persistent_volume_uuid(_path: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        // Wire to getattrlist(ATTR_VOL_UUID) or NSURLVolumeUUIDStringKey on macOS.
        "macos-vol-uuid-stub".to_string()
    }
    #[cfg(target_os = "windows")]
    {
        // Wire to GetVolumeNameForVolumeMountPointW GUID on Windows.
        "win-vol-guid-stub".to_string()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        "vol-local-default".to_string()
    }
}

/// Returns inode (macOS/Unix) or NTFS File ID (Windows).
pub fn file_id_for_path(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).ok().map(|m| m.ino().to_string())
    }
    #[cfg(windows)]
    {
        // Wire to GetFileInformationByHandleEx(FileIdInfo) on Windows.
        let _ = path;
        None
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}
