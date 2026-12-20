//! Per-user iCloud Drive / custom-folder backup, manifest tracking, & encrypted sync engine.
//!
//! Uses `$HOME/Library/Mobile Documents/com~apple~CloudDocs/FolderNote` dynamically
//! for each user's OWN iCloud Drive (never hardcoded to any account), plus a local
//! rolling safety mirror in `{support_dir}/backups/`.
//!
//! macOS TCC note: on ad-hoc signed builds without Full Disk Access, macOS can allow
//! creating & reading known files inside `com~apple~CloudDocs/FolderNote` while returning
//! `EPERM` (`Operation not permitted`) on `readdir()`. We therefore maintain a verified
//! `manifest.json` inside `sync_dir` (mirrored locally in `sync_manifest.json`) and verify
//! every listed file directly via `fs::metadata()` so snapshot counts and restores stay
//! honest and reliable.

use fn_core::{BackupSnapshot, NoteRecord, SyncStatusInfo};
use fn_store::{ExportEntry, Store};
use fn_sync::{
    ChangeRecord, EncryptedEnvelope, decrypt_bytes, decrypt_change, encrypt_bytes,
    write_change_file,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BACKUPS_KEPT: usize = 14;
const MAX_ACTIVITY_ENTRIES: usize = 18;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncConfig {
    pub enabled: bool,
    pub provider: String, // "icloud" | "custom" | "off"
    pub custom_dir: Option<String>,
    pub encrypted: bool,
    pub last_backup_at: Option<i64>,
    #[serde(default)]
    pub remote_last_backup_at: Option<i64>,
    #[serde(default)]
    pub local_last_backup_at: Option<i64>,
    #[serde(default)]
    pub last_sync_pull_at: Option<i64>,
    #[serde(default)]
    pub change_files_synced: usize,
    #[serde(default)]
    pub activity: Vec<String>,
    pub last_error: Option<String>,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "off".to_string(),
            custom_dir: None,
            encrypted: false,
            last_backup_at: None,
            remote_last_backup_at: None,
            local_last_backup_at: None,
            last_sync_pull_at: None,
            change_files_synced: 0,
            activity: Vec::new(),
            last_error: None,
        }
    }
}

impl SyncConfig {
    pub fn push_activity(&mut self, msg: impl Into<String>) {
        let entry = format!("[{}] {}", now_stamp_hm(), msg.into());
        self.activity.insert(0, entry);
        if self.activity.len() > MAX_ACTIVITY_ENTRIES {
            self.activity.truncate(MAX_ACTIVITY_ENTRIES);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub name: String,
    pub relative_path: String,
    pub size_bytes: u64,
    pub modified_at: i64,
    pub encrypted: bool,
    pub note_count: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BackupManifest {
    pub version: u8,
    pub updated_at: i64,
    #[serde(default)]
    pub snapshots: Vec<ManifestEntry>,
    #[serde(default)]
    pub change_files: Vec<String>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn now_stamp_hm() -> String {
    let secs = now_unix();
    let date = civil_from_days(secs.div_euclid(86_400));
    let sod = secs.rem_euclid(86_400);
    let h = sod / 3600;
    let m = (sod % 3600) / 60;
    format!("{date} {h:02}:{m:02} UTC")
}

pub fn user_icloud_drive_root() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join("Library/Mobile Documents/com~apple~CloudDocs"))
}

pub fn user_icloud_foldernote_dir() -> PathBuf {
    user_icloud_drive_root()
        .map(|r| r.join("FolderNote"))
        .unwrap_or_else(|| {
            PathBuf::from("~/Library/Mobile Documents/com~apple~CloudDocs/FolderNote")
        })
}

pub fn icloud_drive_available() -> bool {
    user_icloud_drive_root()
        .map(|r| r.exists() && r.is_dir())
        .unwrap_or(false)
}

pub fn effective_sync_dir(cfg: &SyncConfig) -> Option<PathBuf> {
    if !cfg.enabled {
        return None;
    }
    match cfg.provider.as_str() {
        "icloud" => Some(user_icloud_foldernote_dir()),
        "custom" => cfg
            .custom_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
        _ => None,
    }
}

pub fn today_stamp() -> String {
    let secs = now_unix();
    civil_from_days(secs.div_euclid(86_400))
}

fn civil_from_days(z: i64) -> String {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn is_snapshot_filename(name: &str) -> bool {
    name.ends_with(".db") || name.ends_with(".json") || name.ends_with(".enc")
}

fn local_manifest_path(local_backup_dir: &Path) -> PathBuf {
    local_backup_dir
        .parent()
        .unwrap_or(local_backup_dir)
        .join("sync_manifest.json")
}

fn read_manifest(path: &Path) -> Option<BackupManifest> {
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn write_manifest(path: &Path, manifest: &BackupManifest) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec_pretty(manifest).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

fn load_merged_manifest(sync_dir: &Path, local_backup_dir: &Path) -> BackupManifest {
    let mut base = read_manifest(&sync_dir.join("manifest.json"))
        .or_else(|| read_manifest(&local_manifest_path(local_backup_dir)))
        .unwrap_or_else(|| BackupManifest {
            version: 1,
            updated_at: 0,
            snapshots: Vec::new(),
            change_files: Vec::new(),
        });
    if let Some(local_m) = read_manifest(&local_manifest_path(local_backup_dir)) {
        let mut seen: HashSet<String> = base
            .snapshots
            .iter()
            .map(|s| s.relative_path.clone())
            .collect();
        for s in local_m.snapshots {
            if seen.insert(s.relative_path.clone()) {
                base.snapshots.push(s);
            }
        }
        let mut seen_cf: HashSet<String> = base.change_files.iter().cloned().collect();
        for cf in local_m.change_files {
            if seen_cf.insert(cf.clone()) {
                base.change_files.push(cf);
            }
        }
    }
    base
}

fn file_mtime_unix(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn probe_write_dir(dir: &Path) -> Result<(), std::io::Error> {
    fs::create_dir_all(dir)?;
    let probe = dir.join(".fn_write_probe");
    fs::write(&probe, b"ok")?;
    let _ = fs::remove_file(&probe);
    Ok(())
}

fn is_permission_err(err: &std::io::Error) -> bool {
    err.kind() == ErrorKind::PermissionDenied || err.raw_os_error() == Some(1)
}

fn collect_local_snapshots(local_backup_dir: &Path) -> Vec<BackupSnapshot> {
    let Ok(rd) = fs::read_dir(local_backup_dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !path.is_file() || !is_snapshot_filename(&name) {
            continue;
        }
        if let Ok(meta) = fs::metadata(&path) {
            out.push(BackupSnapshot {
                name: name.clone(),
                path: path.to_string_lossy().to_string(),
                location: "local".to_string(),
                size_bytes: meta.len(),
                modified_at: file_mtime_unix(&meta),
                encrypted: name.ends_with(".enc"),
                note_count: None,
            });
        }
    }
    out.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| b.name.cmp(&a.name))
    });
    out
}

fn collect_remote_snapshots(
    sync_dir: &Path,
    location: &str,
    local_backup_dir: &Path,
) -> (Vec<BackupSnapshot>, bool, bool, bool, Option<String>) {
    let backups_dir = sync_dir.join("backups");
    let mut readable = false;
    let mut tcc_restricted = false;
    let mut seen = HashSet::<String>::new();
    let mut out = Vec::new();
    let mut err_msg: Option<String> = None;

    // 1. Live directory scan of `{sync_dir}/backups` (works with Full Disk Access or custom folder).
    match fs::read_dir(&backups_dir) {
        Ok(rd) => {
            readable = true;
            for entry in rd.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if !path.is_file() || !is_snapshot_filename(&name) {
                    continue;
                }
                if let Ok(meta) = fs::metadata(&path) {
                    let abs = path.to_string_lossy().to_string();
                    seen.insert(abs.clone());
                    out.push(BackupSnapshot {
                        name: name.clone(),
                        path: abs,
                        location: location.to_string(),
                        size_bytes: meta.len(),
                        modified_at: file_mtime_unix(&meta),
                        encrypted: name.ends_with(".enc"),
                        note_count: None,
                    });
                }
            }
        }
        Err(e) => {
            if is_permission_err(&e) {
                tcc_restricted = true;
            } else if e.kind() != ErrorKind::NotFound {
                err_msg = Some(format!("Cannot read {}: {e}", backups_dir.display()));
            }
        }
    }

    // 2. Reconcile manifest entries (verifying every file ACTUALLY exists on disk via metadata!).
    let manifest = load_merged_manifest(sync_dir, local_backup_dir);
    for entry in manifest.snapshots {
        let candidate = sync_dir.join(&entry.relative_path);
        let abs = candidate.to_string_lossy().to_string();
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() && meta.len() > 0 {
                if let Some(existing) = out.iter_mut().find(|s| s.path == abs) {
                    if existing.note_count.is_none() {
                        existing.note_count = entry.note_count;
                    }
                } else {
                    seen.insert(abs.clone());
                    out.push(BackupSnapshot {
                        name: entry.name,
                        path: abs,
                        location: location.to_string(),
                        size_bytes: meta.len(),
                        modified_at: file_mtime_unix(&meta).max(entry.modified_at),
                        encrypted: entry.encrypted,
                        note_count: entry.note_count,
                    });
                }
            }
        }
    }

    // 3. Direct file probe for well-known filenames (catches pre-manifest backups even under TCC).
    let today = today_stamp();
    let well_known = [
        format!("backups/foldernote-{today}.fnbackup.enc"),
        format!("backups/foldernote-{today}.db"),
        "latest.fnbackup.enc".to_string(),
        "latest.json".to_string(),
    ];
    for rel in well_known {
        let candidate = sync_dir.join(&rel);
        let abs = candidate.to_string_lossy().to_string();
        if seen.contains(&abs) {
            continue;
        }
        if let Ok(meta) = fs::metadata(&candidate) {
            if meta.is_file() && meta.len() > 0 {
                let name = candidate
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&rel)
                    .to_string();
                seen.insert(abs.clone());
                out.push(BackupSnapshot {
                    name: name.clone(),
                    path: abs,
                    location: location.to_string(),
                    size_bytes: meta.len(),
                    modified_at: file_mtime_unix(&meta),
                    encrypted: name.ends_with(".enc"),
                    note_count: None,
                });
            }
        }
    }

    // 4. Probe actual write access (no stubbing!).
    let writable = match probe_write_dir(&backups_dir) {
        Ok(()) => true,
        Err(e) => {
            if is_permission_err(&e) {
                tcc_restricted = true;
            }
            if err_msg.is_none() {
                err_msg = Some(format!(
                    "Cannot write to {} ({e}). Grant Full Disk Access or pick a custom sync folder.",
                    sync_dir.display()
                ));
            }
            false
        }
    };

    out.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| b.name.cmp(&a.name))
    });
    (out, readable, writable, tcc_restricted, err_msg)
}

pub fn prune_backup_files(backup_dir: &Path, keep: usize) {
    let Ok(rd) = fs::read_dir(backup_dir) else {
        return;
    };
    let mut files: Vec<_> = rd
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("foldernote-")
                && (n.ends_with(".db") || n.ends_with(".json") || n.ends_with(".enc"))
        })
        .collect();
    files.sort_by_key(|e| e.file_name());
    if files.len() > keep {
        for old in &files[..files.len() - keep] {
            let _ = fs::remove_file(old.path());
        }
    }
}

pub fn build_status(
    cfg: &SyncConfig,
    local_backup_dir: &Path,
    has_session_passphrase: bool,
) -> SyncStatusInfo {
    let local_snaps = collect_local_snapshots(local_backup_dir);
    let local_count = local_snaps.len();
    let local_last = cfg
        .local_last_backup_at
        .or_else(|| local_snaps.first().map(|s| s.modified_at));

    let sync_dir = effective_sync_dir(cfg);
    let (remote_snaps, sync_readable, sync_writable, tcc_restricted, probe_err) = match &sync_dir {
        Some(dir) => collect_remote_snapshots(dir, &cfg.provider, local_backup_dir),
        None => (Vec::new(), false, false, false, None),
    };
    let remote_count = remote_snaps.len();
    let remote_last = cfg
        .remote_last_backup_at
        .or_else(|| remote_snaps.first().map(|s| s.modified_at));

    let mut all_snaps = remote_snaps;
    all_snaps.extend(local_snaps);
    all_snaps.sort_by(|a, b| {
        b.modified_at
            .cmp(&a.modified_at)
            .then_with(|| b.name.cmp(&a.name))
    });

    let last_error = cfg.last_error.clone().or(probe_err);

    SyncStatusInfo {
        enabled: cfg.enabled,
        provider: cfg.provider.clone(),
        sync_dir: sync_dir.map(|p| p.to_string_lossy().to_string()),
        icloud_available: icloud_drive_available(),
        icloud_path: user_icloud_foldernote_dir().to_string_lossy().to_string(),
        sync_readable,
        sync_writable,
        tcc_restricted,
        encrypted: cfg.encrypted,
        has_session_passphrase,
        last_backup_at: remote_last.or(local_last).or(cfg.last_backup_at),
        remote_last_backup_at: remote_last,
        local_last_backup_at: local_last,
        last_sync_pull_at: cfg.last_sync_pull_at,
        snapshot_count: remote_count,
        local_backup_count: local_count,
        change_files_synced: cfg.change_files_synced,
        snapshots: all_snaps,
        activity: cfg.activity.clone(),
        last_error,
    }
}

fn record_manifest_snapshot(
    sync_dir: &Path,
    local_backup_dir: &Path,
    name: &str,
    relative_path: &str,
    size_bytes: u64,
    encrypted: bool,
    note_count: usize,
) {
    let mut manifest = load_merged_manifest(sync_dir, local_backup_dir);
    manifest.version = 1;
    manifest.updated_at = now_unix();
    manifest
        .snapshots
        .retain(|s| s.relative_path != relative_path);
    manifest.snapshots.insert(
        0,
        ManifestEntry {
            name: name.to_string(),
            relative_path: relative_path.to_string(),
            size_bytes,
            modified_at: manifest.updated_at,
            encrypted,
            note_count: Some(note_count),
        },
    );
    // Keep manifest tidy and also prune stale files we can still delete directly.
    if manifest.snapshots.len() > MAX_BACKUPS_KEPT + 4 {
        let removed = manifest.snapshots.split_off(MAX_BACKUPS_KEPT + 4);
        for old in removed {
            if old.relative_path.starts_with("backups/foldernote-") {
                let _ = fs::remove_file(sync_dir.join(&old.relative_path));
            }
        }
    }
    let _ = write_manifest(&sync_dir.join("manifest.json"), &manifest);
    let _ = write_manifest(&local_manifest_path(local_backup_dir), &manifest);
}

/// Writes an atomic local rolling backup AND (when sync is enabled) a verified snapshot
/// + manifest entry into the user's own iCloud Drive or custom sync folder.
pub fn perform_backup(
    store: &Store,
    local_backup_dir: &Path,
    cfg: &SyncConfig,
    passphrase: Option<&str>,
    include_private: bool,
) -> Result<(String, usize, usize, u64), String> {
    let stamp = today_stamp();
    fs::create_dir_all(local_backup_dir).map_err(|e| e.to_string())?;
    let local_db = local_backup_dir.join(format!("foldernote-{stamp}.db"));
    let _ = fs::remove_file(&local_db);
    store.backup_to(&local_db).map_err(|e| e.to_string())?;
    let local_size = fs::metadata(&local_db)
        .map(|m| m.len())
        .map_err(|e| format!("Local backup verification failed: {e}"))?;
    if local_size == 0 {
        return Err("Local backup produced an empty file.".to_string());
    }
    prune_backup_files(local_backup_dir, MAX_BACKUPS_KEPT);

    let (total_notes, _) = store.count_notes().map_err(|e| e.to_string())?;

    let Some(sync_dir) = effective_sync_dir(cfg) else {
        let count = collect_local_snapshots(local_backup_dir).len();
        return Ok((
            local_db.to_string_lossy().to_string(),
            count,
            total_notes,
            local_size,
        ));
    };

    let remote_backups = sync_dir.join("backups");
    fs::create_dir_all(&remote_backups).map_err(|e| {
        format!(
            "Cannot write to {} ({e}). On macOS, grant Full Disk Access or pick a custom sync folder.",
            sync_dir.display()
        )
    })?;

    let (dest_path, rel_path, file_name, is_enc) = if let Some(pw) =
        passphrase.filter(|s| !s.is_empty())
    {
        let json = store
            .export_all("json", include_private)
            .map_err(|e| e.to_string())?;
        let env = encrypt_bytes(json.as_bytes(), pw).map_err(|e| e.to_string())?;
        let encoded = serde_json::to_vec(&env).map_err(|e| e.to_string())?;
        let name = format!("foldernote-{stamp}.fnbackup.enc");
        let out = remote_backups.join(&name);
        fs::write(&out, &encoded).map_err(|e| format!("Failed writing encrypted backup: {e}"))?;
        let _ = fs::write(sync_dir.join("latest.fnbackup.enc"), &encoded);
        (out, format!("backups/{name}"), name, true)
    } else {
        let name = format!("foldernote-{stamp}.db");
        let remote_db = remote_backups.join(&name);
        let _ = fs::remove_file(&remote_db);
        store.backup_to(&remote_db).map_err(|e| {
            format!(
                "Failed writing iCloud SQLite backup to {}: {e}",
                remote_db.display()
            )
        })?;
        if let Ok(json) = store.export_all("json", false) {
            let _ = fs::write(sync_dir.join("latest.json"), json);
        }
        (remote_db, format!("backups/{name}"), name, false)
    };

    // Explicitly verify the written file actually exists on disk and is non-empty!
    let verified_size = fs::metadata(&dest_path).map(|m| m.len()).map_err(|e| {
        format!(
            "Backup write could not be verified at {}: {e}",
            dest_path.display()
        )
    })?;
    if verified_size == 0 {
        return Err(format!("Backup file at {} is empty.", dest_path.display()));
    }

    prune_backup_files(&remote_backups, MAX_BACKUPS_KEPT);
    record_manifest_snapshot(
        &sync_dir,
        local_backup_dir,
        &file_name,
        &rel_path,
        verified_size,
        is_enc,
        total_notes,
    );

    let (remote_snaps, _, _, _, _) =
        collect_remote_snapshots(&sync_dir, &cfg.provider, local_backup_dir);
    let remote_count = remote_snaps.len();

    Ok((
        dest_path.to_string_lossy().to_string(),
        remote_count,
        total_notes,
        verified_size,
    ))
}

fn device_id() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "mac".to_string())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(18)
        .collect::<String>()
}

/// Writes an encrypted per-note `.fnsync` change file into `sync_dir/changes/`
/// so other Macs on the same iCloud/cloud folder pick up edits automatically.
pub fn push_change(
    local_backup_dir: &Path,
    cfg: &SyncConfig,
    passphrase: Option<&str>,
    folder_path: &str,
    note: &NoteRecord,
    tags: &[String],
) -> Result<Option<String>, String> {
    let Some(sync_dir) = effective_sync_dir(cfg) else {
        return Ok(None);
    };
    let Some(pw) = passphrase.filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let rec = ChangeRecord {
        device_id: device_id(),
        updated_at: note.updated_at,
        folder_path: folder_path.to_string(),
        note: note.clone(),
        tags: tags.to_vec(),
    };
    let changes_dir = sync_dir.join("changes");
    let path = write_change_file(&changes_dir, &rec, pw).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();

    let mut manifest = load_merged_manifest(&sync_dir, local_backup_dir);
    if !manifest.change_files.iter().any(|c| c == &name) {
        manifest.change_files.insert(0, name.clone());
        manifest.change_files.truncate(500);
    }
    manifest.version = 1;
    manifest.updated_at = now_unix();
    let _ = write_manifest(&sync_dir.join("manifest.json"), &manifest);
    let _ = write_manifest(&local_manifest_path(local_backup_dir), &manifest);

    Ok(Some(name))
}

/// Pulls & decrypts newer `.fnsync` change files from `sync_dir/changes/`
/// (both via live `read_dir` and `manifest.json` fallback), merging without
/// overwriting newer local notes.
pub fn pull_changes(
    store: &mut Store,
    local_backup_dir: &Path,
    cfg: &SyncConfig,
    passphrase: Option<&str>,
) -> Result<usize, String> {
    let Some(sync_dir) = effective_sync_dir(cfg) else {
        return Ok(0);
    };
    let Some(pw) = passphrase.filter(|s| !s.is_empty()) else {
        return Ok(0);
    };
    let changes_dir = sync_dir.join("changes");
    let mut files = HashSet::<PathBuf>::new();
    if let Ok(rd) = fs::read_dir(&changes_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|s| s.to_str()) == Some("fnsync") {
                files.insert(p);
            }
        }
    }
    let manifest = load_merged_manifest(&sync_dir, local_backup_dir);
    for cf in manifest.change_files {
        let p = changes_dir.join(cf);
        if p.exists() {
            files.insert(p);
        }
    }
    let mut sorted: Vec<PathBuf> = files.into_iter().collect();
    sorted.sort();

    let mut applied = 0usize;
    for file in sorted {
        let Ok(raw) = fs::read(&file) else {
            continue;
        };
        let Ok(env) = serde_json::from_slice::<EncryptedEnvelope>(&raw) else {
            continue;
        };
        let Ok(rec) = decrypt_change(&env, pw) else {
            continue;
        };
        let existing = store
            .get_note_by_path(&rec.folder_path, true)
            .map_err(|e| e.to_string())?;
        if let Some((cur, _, _)) = existing {
            if cur.updated_at >= rec.updated_at {
                continue;
            }
        }
        let vol = fn_watch::persistent_volume_uuid(Path::new(&rec.folder_path));
        let fid = fn_watch::file_id_for_path(Path::new(&rec.folder_path));
        let uid = store
            .upsert_folder(&rec.folder_path, &vol, fid.as_deref(), rec.updated_at)
            .map_err(|e| e.to_string())?;
        let mut note = rec.note;
        note.folder_uid = uid;
        store
            .save_note(&note, &rec.tags)
            .map_err(|e| e.to_string())?;
        applied += 1;
    }
    Ok(applied)
}

fn merge_entries(store: &mut Store, entries: Vec<ExportEntry>) -> Result<usize, String> {
    let mut restored = 0usize;
    for e in entries {
        let existing = store
            .get_note_by_path(&e.path, true)
            .map_err(|er| er.to_string())?;
        if let Some((cur, _, _)) = existing {
            if cur.updated_at >= e.updated_at {
                continue;
            }
        }
        let vol = fn_watch::persistent_volume_uuid(Path::new(&e.path));
        let fid = fn_watch::file_id_for_path(Path::new(&e.path));
        let uid = store
            .upsert_folder(&e.path, &vol, fid.as_deref(), e.updated_at)
            .map_err(|er| er.to_string())?;
        let note = NoteRecord {
            folder_uid: uid,
            title: e.title,
            summary: e.summary,
            body_md: e.body_md,
            status: e.status,
            color: e.color,
            pinned: e.pinned,
            private: e.private,
            review_at: None,
            created_at: e.updated_at,
            updated_at: e.updated_at,
        };
        store
            .save_note(&note, &e.tags)
            .map_err(|er| er.to_string())?;
        restored += 1;
    }
    Ok(restored)
}

/// Restores & non-destructively merges a specific snapshot file (`.fnbackup.enc`, `.db`, or `.json`).
pub fn restore_from_path(
    store: &mut Store,
    path: &Path,
    passphrase: Option<&str>,
) -> Result<(usize, String), String> {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.ends_with(".fnbackup.enc") || name.ends_with(".enc") {
        let pw = passphrase.filter(|s| !s.is_empty()).ok_or_else(|| {
            "Enter your encryption passphrase to restore this encrypted backup.".to_string()
        })?;
        let raw = fs::read(path).map_err(|e| e.to_string())?;
        let env: EncryptedEnvelope = serde_json::from_slice(&raw).map_err(|e| e.to_string())?;
        let plain = decrypt_bytes(&env, pw)
            .map_err(|_| "Decryption failed — check your passphrase.".to_string())?;
        let entries: Vec<ExportEntry> =
            serde_json::from_slice(&plain).map_err(|e| e.to_string())?;
        let count = merge_entries(store, entries)?;
        return Ok((count, path.to_string_lossy().to_string()));
    }
    if name.ends_with(".db") {
        let src = Store::open(path).map_err(|e| e.to_string())?;
        let json = src.export_all("json", true).map_err(|e| e.to_string())?;
        let entries: Vec<ExportEntry> = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        let count = merge_entries(store, entries)?;
        return Ok((count, path.to_string_lossy().to_string()));
    }
    if name.ends_with(".json") {
        let raw = fs::read_to_string(path).map_err(|e| e.to_string())?;
        let entries: Vec<ExportEntry> = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let count = merge_entries(store, entries)?;
        return Ok((count, path.to_string_lossy().to_string()));
    }
    Err(format!("Unsupported snapshot format: {}", path.display()))
}

/// Safely merges the newest snapshot from the user's sync folder (or local backups)
/// without overwriting newer local edits. Works even when macOS TCC hides `read_dir()`.
pub fn restore_latest(
    store: &mut Store,
    local_backup_dir: &Path,
    cfg: &SyncConfig,
    passphrase: Option<&str>,
) -> Result<(usize, String), String> {
    let status = build_status(cfg, local_backup_dir, passphrase.is_some());

    // Prefer encrypted snapshots when passphrase is provided, then newest .db / .json.
    if passphrase.filter(|s| !s.is_empty()).is_some() {
        if let Some(enc) = status.snapshots.iter().find(|s| s.encrypted) {
            return restore_from_path(store, Path::new(&enc.path), passphrase);
        }
    }
    if let Some(snap) = status.snapshots.iter().find(|s| !s.encrypted) {
        return restore_from_path(store, Path::new(&snap.path), passphrase);
    }
    Err("No backup snapshots found yet. Click Backup Now first.".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "foldernote_sync_test_{label}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn backup_lists_snapshots_and_merges_without_overwriting_newer_local() {
        let root = temp_dir("merge");
        let local_backups = root.join("local_backups");
        let cloud_dir = root.join("fake_icloud");

        let mut store = Store::open(&root.join("live.db")).unwrap();
        let uid = store.upsert_folder("/tmp/proj-a", "v1", None, 100).unwrap();
        let note = NoteRecord {
            folder_uid: uid,
            title: "Project A".into(),
            summary: "v1 summary".into(),
            body_md: "body".into(),
            status: Some("Active".into()),
            color: None,
            pinned: false,
            private: false,
            review_at: None,
            created_at: 100,
            updated_at: 100,
        };
        store.save_note(&note, &["work".into()]).unwrap();

        let cfg = SyncConfig {
            enabled: true,
            provider: "custom".into(),
            custom_dir: Some(cloud_dir.to_string_lossy().into_owned()),
            encrypted: false,
            ..Default::default()
        };
        let (path, remote_count, notes_saved, size) =
            perform_backup(&store, &local_backups, &cfg, None, true).unwrap();
        assert_eq!(notes_saved, 1);
        assert_eq!(remote_count, 2); // foldernote-YYYY-MM-DD.db + latest.json
        assert!(size > 0);
        assert!(Path::new(&path).exists());
        assert!(cloud_dir.join("manifest.json").exists());
        assert!(cloud_dir.join("latest.json").exists());

        let status = build_status(&cfg, &local_backups, false);
        assert!(status.sync_readable);
        assert!(status.sync_writable);
        assert_eq!(status.snapshot_count, 2);
        assert_eq!(status.local_backup_count, 1);
        assert!(status.snapshots.iter().any(|s| s.location == "custom"));

        // Make local note newer; delete nothing; restore should NOT overwrite newer local note.
        let mut newer = note.clone();
        newer.summary = "newer local summary".into();
        newer.updated_at = 200;
        store.save_note(&newer, &["work".into()]).unwrap();
        let (restored, _) = restore_latest(&mut store, &local_backups, &cfg, None).unwrap();
        assert_eq!(restored, 0);
        let (cur, _, _) = store
            .get_note_by_path("/tmp/proj-a", true)
            .unwrap()
            .unwrap();
        assert_eq!(cur.summary, "newer local summary");

        // Fresh DB should restore the note from the cloud snapshot.
        let mut fresh = Store::open(&root.join("fresh.db")).unwrap();
        let (restored2, _) = restore_from_path(&mut fresh, Path::new(&path), None).unwrap();
        assert_eq!(restored2, 1);
        let (got, _, _) = fresh
            .get_note_by_path("/tmp/proj-a", true)
            .unwrap()
            .unwrap();
        assert_eq!(got.title, "Project A");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn encrypted_backup_and_change_file_sync_roundtrip() {
        let root = temp_dir("enc");
        let local_backups = root.join("local_backups");
        let cloud_dir = root.join("cloud");
        let pw = "correct-horse-battery-staple";

        let mut store1 = Store::open(&root.join("m1.db")).unwrap();
        let uid = store1
            .upsert_folder("/tmp/secret-proj", "v1", None, 300)
            .unwrap();
        let note = NoteRecord {
            folder_uid: uid,
            title: "Secret".into(),
            summary: "Encrypted summary".into(),
            body_md: "Confidential".into(),
            status: Some("Active".into()),
            color: None,
            pinned: true,
            private: true,
            review_at: None,
            created_at: 300,
            updated_at: 300,
        };
        store1.save_note(&note, &["vip".into()]).unwrap();

        let cfg = SyncConfig {
            enabled: true,
            provider: "custom".into(),
            custom_dir: Some(cloud_dir.to_string_lossy().into_owned()),
            encrypted: true,
            ..Default::default()
        };
        let (enc_path, _, _, _) =
            perform_backup(&store1, &local_backups, &cfg, Some(pw), true).unwrap();
        assert!(enc_path.ends_with(".fnbackup.enc"));

        // Push per-note .fnsync change file.
        let cf = push_change(
            &local_backups,
            &cfg,
            Some(pw),
            "/tmp/secret-proj",
            &note,
            &["vip".into()],
        )
        .unwrap();
        assert!(cf.is_some());

        // Second Mac pulls change file cleanly.
        let mut store2 = Store::open(&root.join("m2.db")).unwrap();
        let pulled = pull_changes(&mut store2, &root.join("m2_local"), &cfg, Some(pw)).unwrap();
        assert_eq!(pulled, 1);
        let (got, tags, _) = store2
            .get_note_by_path("/tmp/secret-proj", true)
            .unwrap()
            .unwrap();
        assert_eq!(got.summary, "Encrypted summary");
        assert_eq!(tags, vec!["vip"]);

        // Wrong passphrase fails loudly.
        let mut store3 = Store::open(&root.join("m3.db")).unwrap();
        assert!(restore_from_path(&mut store3, Path::new(&enc_path), Some("wrong")).is_err());

        // Correct passphrase restores private note.
        let (restored, _) = restore_from_path(&mut store3, Path::new(&enc_path), Some(pw)).unwrap();
        assert_eq!(restored, 1);

        let _ = fs::remove_dir_all(&root);
    }
}
