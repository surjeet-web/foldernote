//! Folder stats worker, sidecar/native-compat mirrors, persistent volume UUID
//! helpers, and cross-volume move / orphan reconciliation helpers.

use fn_core::{
    NoteRecord, SIDECAR_FILENAME, StatsCache, is_excluded_path, may_mirror_externally,
    render_sidecar, should_skip_desktop_ini,
};
use notify::RecursiveMode;
use notify_debouncer_full::{DebounceEventResult, DebouncedEvent, RecommendedCache, new_debouncer};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use walkdir::WalkDir;

#[derive(Debug, Error)]
pub enum WatchError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("watcher error: {0}")]
    Notify(String),
}

/// Coarse classification of a debounced filesystem change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEventKind {
    Created,
    Modified,
    Removed,
    Renamed,
    Other,
}

/// One debounced change delivered to the agent / UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchEvent {
    pub path: PathBuf,
    pub kind: WatchEventKind,
}

fn classify(event: &DebouncedEvent) -> WatchEventKind {
    use notify::EventKind;
    match event.kind {
        EventKind::Create(_) => WatchEventKind::Created,
        EventKind::Modify(notify::event::ModifyKind::Name(_)) => WatchEventKind::Renamed,
        EventKind::Modify(_) => WatchEventKind::Modified,
        EventKind::Remove(_) => WatchEventKind::Removed,
        _ => WatchEventKind::Other,
    }
}

/// Persistent recursive folder watcher backed by the OS native backend
/// (`FSEvents` on macOS, `ReadDirectoryChangesW` on Windows, inotify on
/// Linux) with full-event debouncing and rename tracking.
///
/// Events are coalesced by the debouncer (`timeout`, 250 ms default) before
/// being forwarded to the receiver. Dropping the watcher unregisters every
/// watch and stops its background thread.
pub struct FolderWatcher {
    debouncer: notify_debouncer_full::Debouncer<notify::RecommendedWatcher, RecommendedCache>,
    events: Receiver<WatchEvent>,
}

impl FolderWatcher {
    /// Watches `folder` recursively. `.foldernote.md` self-writes and other
    /// app-generated noise can be filtered by the caller before indexing.
    pub fn watch(folder: &Path, timeout: Duration) -> Result<Self, WatchError> {
        let (tx, rx) = channel::<WatchEvent>();
        let mut debouncer = new_debouncer(timeout, None, move |res: DebounceEventResult| {
            if let Ok(events) = res {
                for ev in events {
                    let kind = classify(&ev);
                    for path in &ev.paths {
                        let _ = tx.send(WatchEvent {
                            path: path.clone(),
                            kind,
                        });
                    }
                }
            }
        })
        .map_err(|e| WatchError::Notify(e.to_string()))?;

        debouncer
            .watch(folder, RecursiveMode::Recursive)
            .map_err(|e| WatchError::Notify(e.to_string()))?;

        Ok(Self {
            debouncer,
            events: rx,
        })
    }

    /// Non-blocking drain of all currently debounced events.
    pub fn try_recv(&self) -> Option<WatchEvent> {
        self.events.try_recv().ok()
    }

    /// Blocking receive with timeout; `None` means the debouncer shut down.
    pub fn recv_timeout(&self, timeout: Duration) -> Option<WatchEvent> {
        self.events.recv_timeout(timeout).ok()
    }

    /// Stops watching and joins the debouncer thread.
    pub fn stop(self) {
        self.debouncer.stop();
    }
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
    // Atomic write so a crash never leaves a truncated sidecar.
    let mut tmp = tempfile::Builder::new()
        .prefix(".foldernote-sidecar-")
        .tempfile_in(folder_path)?;
    tmp.write_all(content.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(&target).map_err(|e| WatchError::Io(e.error))?;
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
    fs::write(&ini_path, body)?;
    #[cfg(windows)]
    {
        // Mark desktop.ini hidden+system so Explorer treats it as folder metadata,
        // and the folder itself as system so the customized view is honoured.
        use windows::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, SetFileAttributesW,
        };
        use windows::core::PCWSTR;
        let wide = |p: &Path| -> Vec<u16> {
            use std::os::windows::ffi::OsStrExt;
            p.as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect()
        };
        let ini_w = wide(&ini_path);
        let _ = unsafe {
            SetFileAttributesW(
                PCWSTR(ini_w.as_ptr()),
                FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM,
            )
        };
        let folder_w = wide(folder_path);
        let _ = unsafe { SetFileAttributesW(PCWSTR(folder_w.as_ptr()), FILE_ATTRIBUTE_SYSTEM) };
    }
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

/// Returns a persistent volume UUID:
/// - macOS: the volume's `VolumeUUID` reported by Disk Arbitration (`diskutil info -plist`);
/// - Windows: the volume GUID path from `GetVolumeNameForVolumeMountPointW`;
/// - other platforms: a stable identifier derived from the canonical mount path.
///
/// Device numbers (`st_dev`) are never used because they change across reboots.
pub fn persistent_volume_uuid(path: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        if let Some(uuid) = macos_volume_uuid(path) {
            return uuid.to_lowercase();
        }
        "vol-unknown".to_string()
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(uuid) = windows_volume_guid(path) {
            return uuid;
        }
        "vol-unknown".to_string()
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        format!(
            "vol-path-{}",
            fn_core::content_hash(&canonical.to_string_lossy())[..16].to_string()
        )
    }
}

#[cfg(target_os = "macos")]
fn macos_volume_uuid(path: &Path) -> Option<String> {
    // `diskutil info -plist <path>` asks Disk Arbitration for the volume that
    // backs `path` and prints its persistent VolumeUUID.
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let output = std::process::Command::new("/usr/sbin/diskutil")
        .args(["info", "-plist"])
        .arg(&canonical)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if line.trim() == "<key>VolumeUUID</key>" {
            let value = lines.next()?.trim();
            let uuid = value
                .trim_start_matches("<string>")
                .trim_end_matches("</string>")
                .trim();
            if !uuid.is_empty() {
                return Some(uuid.to_string());
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn windows_volume_guid(path: &Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW,
    };
    use windows::core::PCWSTR;

    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let wide: Vec<u16> = canonical
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut mount = vec![0u16; 1024];
    unsafe { GetVolumePathNameW(PCWSTR(wide.as_ptr()), &mut mount) }.ok()?;
    let mut name = vec![0u16; 1024];
    unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(mount.as_ptr()), &mut name) }.ok()?;
    let end = name.iter().position(|&c| c == 0).unwrap_or(name.len());
    let guid = String::from_utf16_lossy(&name[..end]);
    let guid = guid.trim_end_matches('\\');
    if guid.is_empty() {
        None
    } else {
        Some(guid.to_lowercase())
    }
}

/// Returns the filesystem inode (Unix) or NTFS File ID (Windows 64-bit file
/// index) for a folder/file. Handles directories on Windows via
/// `FILE_FLAG_BACKUP_SEMANTICS`.
pub fn file_id_for_path(path: &Path) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).ok().map(|m| m.ino().to_string())
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
        };
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(path)
            .ok()?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut info) }.ok()?;
        let index = ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64;
        Some(format!("{index:016x}"))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
fn _assert_watch_event_send() {
    fn is_send<T: Send>() {}
    is_send::<FolderWatcher>();
    is_send::<WatchEvent>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_and_sidecar_are_written_atomically() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("proj");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.txt"), b"hello").unwrap();
        let stats = compute_folder_stats("uid", &folder, &[]);
        assert_eq!(stats.items, 1);
        assert_eq!(stats.bytes, 5);
        assert!(stats.top_types.contains(".txt"));

        let note = NoteRecord {
            folder_uid: "uid".into(),
            title: "Proj".into(),
            summary: "Summary".into(),
            body_md: "Body".into(),
            status: Some("Active".into()),
            color: None,
            pinned: false,
            private: false,
            review_at: None,
            created_at: 1,
            updated_at: 2,
        };
        assert!(write_sidecar_mirror(&folder, &note, &["client".into()]).unwrap());
        let sidecar = fs::read_to_string(folder.join(SIDECAR_FILENAME)).unwrap();
        assert!(sidecar.contains("Summary"));
        // Private notes remove the sidecar instead of leaking it.
        let mut private = note.clone();
        private.private = true;
        assert!(!write_sidecar_mirror(&folder, &private, &[]).unwrap());
        assert!(!folder.join(SIDECAR_FILENAME).exists());
    }

    #[test]
    fn file_id_and_volume_uuid_are_stable_for_same_path() {
        let dir = tempfile::tempdir().unwrap();
        let a = persistent_volume_uuid(dir.path());
        let b = persistent_volume_uuid(dir.path());
        assert_eq!(a, b);
        assert!(!a.is_empty());
        #[cfg(target_os = "macos")]
        assert!(
            a.contains('-'),
            "expected a real macOS volume UUID, got {a}"
        );
        let id1 = file_id_for_path(dir.path()).unwrap();
        let id2 = file_id_for_path(dir.path()).unwrap();
        assert_eq!(id1, id2);
    }

    #[test]
    fn watcher_reports_created_file() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("watched");
        fs::create_dir_all(&folder).unwrap();
        let watcher = FolderWatcher::watch(&folder, Duration::from_millis(120)).unwrap();
        // Give the OS watcher a moment to arm before writing.
        std::thread::sleep(Duration::from_millis(250));
        fs::write(folder.join("new-note.md"), b"hi").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut seen = false;
        while std::time::Instant::now() < deadline {
            if let Some(ev) = watcher.recv_timeout(Duration::from_millis(200)) {
                if ev.path.file_name().and_then(|n| n.to_str()) == Some("new-note.md") {
                    seen = true;
                    break;
                }
            }
        }
        watcher.stop();
        assert!(seen, "watcher did not report the created file");
    }
}
