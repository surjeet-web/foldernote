//! Core domain models, templates, checklists, query parser, exclusion rules,
//! sidecar `.foldernote.md` codec, and privacy-gate helpers.

pub mod markdown;
pub mod path_safety;

use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;
use uuid::Uuid;

pub const SIDECAR_FILENAME: &str = ".foldernote.md";

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid query filter: {0}")]
    InvalidQuery(String),
    #[error("invalid sidecar format: {0}")]
    InvalidSidecar(String),
    #[error("unsafe path: {0}")]
    UnsafePath(String),
}

/// Content fingerprint used for duplicate detection and incremental indexing.
pub fn content_hash(content: &str) -> String {
    blake3::hash(content.as_bytes()).to_hex().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FolderRecord {
    pub id: Option<i64>,
    pub uid: String,
    pub path: String,
    /// Persistent volume UUID (macOS) or volume GUID (Windows), never `st_dev` / drive letter.
    pub volume_uuid: String,
    pub file_id: Option<String>,
    pub bookmark: Option<Vec<u8>>,
    pub last_seen_at: i64,
}

impl FolderRecord {
    pub fn new(path: impl Into<String>, volume_uuid: impl Into<String>, now_unix: i64) -> Self {
        Self {
            id: None,
            uid: Uuid::new_v4().to_string(),
            path: path.into(),
            volume_uuid: volume_uuid.into(),
            file_id: None,
            bookmark: None,
            last_seen_at: now_unix,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteRecord {
    pub folder_uid: String,
    pub title: String,
    pub summary: String,
    pub body_md: String,
    pub status: Option<String>,
    pub color: Option<String>,
    pub pinned: bool,
    /// Private notes are locked behind Touch ID / Windows Hello and NEVER written
    /// to `note_fts`, `.foldernote.md`, `desktop.ini`, Finder Comments, Spotlight,
    /// or plaintext exports.
    pub private: bool,
    pub review_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DraftRecord {
    pub folder_uid: String,
    pub title: String,
    pub summary: String,
    pub body_md: String,
    pub saved_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Tag {
    pub id: Option<i64>,
    pub name: String,
    pub color: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteVersion {
    pub id: i64,
    pub folder_uid: String,
    pub body_md: String,
    pub saved_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StatsCache {
    pub folder_uid: String,
    pub items: u64,
    pub bytes: u64,
    pub newest_mtime: i64,
    pub top_types: String,
    pub computed_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChecklistProgress {
    pub done: usize,
    pub total: usize,
}

/// Counts Markdown task items (`- [ ]` / `- [x]` / `- [X]`).
pub fn parse_checklist_progress(body_md: &str) -> ChecklistProgress {
    let mut done = 0;
    let mut total = 0;
    for line in body_md.lines() {
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed
            .strip_prefix("- [")
            .or_else(|| trimmed.strip_prefix("* ["))
        {
            if rest.starts_with(" ] ") || rest == " ]" {
                total += 1;
            } else if rest.starts_with("x] ")
                || rest.starts_with("X] ")
                || rest == "x]"
                || rest == "X]"
            {
                total += 1;
                done += 1;
            }
        }
    }
    ChecklistProgress { done, total }
}

/// Privacy gate: single source of truth controlling every external/indexed surface.
#[inline]
pub fn may_index_note(note: &NoteRecord) -> bool {
    !note.private
}

#[inline]
pub fn may_mirror_externally(note: &NoteRecord) -> bool {
    !note.private
}

#[inline]
pub fn may_export_plaintext(note: &NoteRecord, user_unlocked_and_included: bool) -> bool {
    !note.private || user_unlocked_and_included
}

/// Built-in note templates (Phase 2).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NoteTemplate {
    pub id: &'static str,
    pub label: &'static str,
    pub status: &'static str,
    pub body_md: &'static str,
}

pub fn builtin_templates() -> Vec<NoteTemplate> {
    vec![
        NoteTemplate {
            id: "project",
            label: "Project",
            status: "Active",
            body_md: "## Goal\n\n## Next steps\n- [ ] Scope milestones\n- [ ] Confirm owner\n",
        },
        NoteTemplate {
            id: "client",
            label: "Client",
            status: "Active",
            body_md: "## Client contact\n\n## Deliverables\n- [ ] Send proposal\n- [ ] Final handoff\n",
        },
        NoteTemplate {
            id: "photos",
            label: "Photos",
            status: "Archive",
            body_md: "## Event & date\n\n## Camera / edits\n- [ ] Cull selects\n- [ ] Back up RAWs\n",
        },
        NoteTemplate {
            id: "archive",
            label: "Archive",
            status: "Archive",
            body_md: "## Why archived\n\n## Safe to delete after\n",
        },
        NoteTemplate {
            id: "study",
            label: "Study",
            status: "Active",
            body_md: "## Topic\n\n## Reading list\n- [ ] Core notes\n- [ ] Practice problems\n",
        },
    ]
}

/// Search query supporting `tag:client status:active path:Documents before:2026-06-01`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub tags: Vec<String>,
    pub status: Option<String>,
    pub path_contains: Option<String>,
    pub before_date: Option<String>,
}

pub fn parse_search_query(raw: &str) -> SearchQuery {
    let mut query = SearchQuery::default();
    let mut free_terms = Vec::new();
    for token in raw.split_whitespace() {
        if let Some(v) = token.strip_prefix("tag:") {
            if !v.is_empty() {
                query.tags.push(v.to_lowercase());
            }
        } else if let Some(v) = token.strip_prefix("status:") {
            if !v.is_empty() {
                query.status = Some(v.to_lowercase());
            }
        } else if let Some(v) = token.strip_prefix("path:") {
            if !v.is_empty() {
                query.path_contains = Some(v.to_string());
            }
        } else if let Some(v) = token.strip_prefix("before:") {
            if !v.is_empty() {
                query.before_date = Some(v.to_string());
            }
        } else {
            free_terms.push(token);
        }
    }
    query.text = free_terms.join(" ");
    query
}

/// Default exclusion patterns matching Section 5 & Section 9.
pub const DEFAULT_EXCLUDED_NAMES: &[&str] = &[
    "node_modules",
    ".git",
    "target",
    ".venv",
    "__pycache__",
    "$RECYCLE.BIN",
    "System Volume Information",
];

pub fn is_excluded_path(path: &Path, extra_patterns: &[String]) -> bool {
    for component in path.components() {
        let name = component.as_os_str().to_string_lossy();
        if DEFAULT_EXCLUDED_NAMES
            .iter()
            .any(|ex| ex.eq_ignore_ascii_case(&name))
        {
            return true;
        }
        if extra_patterns
            .iter()
            .any(|ex| ex.eq_ignore_ascii_case(&name))
        {
            return true;
        }
    }
    false
}

/// Returns true if `desktop.ini` mirror writes must be skipped for this folder.
pub fn should_skip_desktop_ini(folder_path: &Path, extra_exclusions: &[String]) -> bool {
    if is_excluded_path(folder_path, extra_exclusions) {
        return true;
    }
    folder_path.join(".git").exists()
}

/// Renders a non-private note to `.foldernote.md` sidecar format.
pub fn render_sidecar(note: &NoteRecord, tags: &[String]) -> Option<String> {
    if !may_mirror_externally(note) {
        return None;
    }
    let tag_line = tags.join(", ");
    let status = note.status.as_deref().unwrap_or("");
    let color = note.color.as_deref().unwrap_or("");
    Some(format!(
        "---\nuid: {uid}\ntitle: {title}\nsummary: {summary}\nstatus: {status}\ncolor: {color}\ntags: [{tag_line}]\n---\n\n{body}\n",
        uid = note.folder_uid,
        title = note.title.replace('\n', " "),
        summary = note.summary.replace('\n', " "),
        body = note.body_md.trim_end(),
    ))
}

const ARCHIVE_EXTS: &[&str] = &[
    ".tar.gz", ".tar.xz", ".tar.bz2", ".tgz", ".zip", ".7z", ".rar", ".tar", ".dmg", ".pkg",
];

const EXCLUDED_FAMILY_BASES: &[&str] = &[
    "untitled",
    "untitled-folder",
    "new-folder",
    "folder",
    "copy",
    "backup",
    "temp",
    "tmp",
    "test",
    "demo",
    "file",
    "doc",
    "docs",
    "image",
    "img",
    "video",
    "screenshot",
    "downloads",
    "desktop",
    "documents",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionParse {
    pub family_key: String,
    pub family_display: String,
    pub version_label: String,
    pub version_nums: Vec<u32>,
    pub is_archive: bool,
    pub archive_ext: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionFamilyMember {
    pub name: String,
    pub path: String,
    pub version_label: String,
    pub version_nums: Vec<u32>,
    pub is_archive: bool,
    pub archive_ext: Option<String>,
    pub is_current: bool,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionFamily {
    pub family_key: String,
    pub family_display: String,
    pub members: Vec<VersionFamilyMember>,
}

fn normalize_family_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if matches!(ch, '-' | '_' | ' ' | '.') && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn strip_archive_ext(name: &str) -> (&str, Option<String>) {
    let lower = name.to_ascii_lowercase();
    for ext in ARCHIVE_EXTS {
        if lower.ends_with(ext) && name.len() > ext.len() {
            let stem = &name[..name.len() - ext.len()];
            return (stem, Some(ext.trim_start_matches('.').to_ascii_lowercase()));
        }
    }
    (name, None)
}

fn is_excluded_base(key: &str, raw_stem: &str) -> bool {
    let lower_stem = raw_stem.trim().to_ascii_lowercase();
    if lower_stem.starts_with("untitled") || key.starts_with("untitled") {
        return true;
    }
    if lower_stem.starts_with("new folder") || key == "new-folder" {
        return true;
    }
    EXCLUDED_FAMILY_BASES.contains(&key)
}

fn parse_dotted_nums(s: &str) -> Option<Vec<u32>> {
    if s.is_empty() {
        return None;
    }
    let mut nums = Vec::new();
    for part in s.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        nums.push(part.parse::<u32>().ok()?);
    }
    Some(nums)
}

/// Parses an explicit trailing version token from a folder or archive name.
///
/// Matches:
/// - `foldernote-app-v1.3`, `foldernote-app-v1.2`, `foldernote-app-v1.3.zip`
/// - `postmark-offline-v5`, `FORGE-v10.0`, `demo-v1.2-rc1`, `demo-ver2`, `demo-r3`
/// - `myproject-1` .. `myproject-9`, `myproject 2`, `myproject-1.2`
///
/// Excludes:
/// - `untitled*`, `new folder*`, generic names (`folder`, `backup`, `temp`, ...)
/// - Unversioned names like `app`, `ui`, `component`, `app-ui-component`, `blueprint-study`
/// - Bare large numbers/years like `my-app-2026` or random IDs.
pub fn parse_version_family(name: &str, is_dir: bool) -> Option<VersionParse> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.starts_with('.') {
        return None;
    }
    let (stem, archive_ext) = strip_archive_ext(trimmed);
    let is_archive = archive_ext.is_some();
    if !is_dir && !is_archive {
        return None;
    }

    // Check raw stem early so "untitled folder 2" is always excluded.
    let lower_stem = stem.to_ascii_lowercase();
    if lower_stem.starts_with("untitled") || lower_stem.starts_with("new folder") {
        return None;
    }

    // Try stripping optional pre-release suffix like "-rc1", "-beta2", "-alpha".
    let mut core = stem;
    let mut prerelease: Option<&str> = None;
    if let Some(idx) = stem.rfind(['-', '_', ' ']) {
        let tail = &stem[idx + 1..];
        let tl = tail.to_ascii_lowercase();
        if tl.starts_with("rc")
            || tl.starts_with("beta")
            || tl.starts_with("alpha")
            || tl.starts_with("pre")
        {
            core = &stem[..idx];
            prerelease = Some(tail);
        }
    }

    // Find the last separator before the version token.
    let sep_idx = core.rfind(['-', '_', ' ', '.'])?;
    let base_raw = core[..sep_idx].trim_end_matches(['-', '_', ' ', '.']);
    let tok = &core[sep_idx + 1..];
    if tok.is_empty() || base_raw.len() < 2 {
        return None;
    }

    // Ensure the separator was not inside a dotted version like "app-v1.3" -> walk back
    // if `base_raw` itself ends in `v<digits>` / `<digits>` separated by `.`.
    let mut actual_base = base_raw;
    let mut actual_tok = tok;
    if parse_dotted_nums(tok).is_some() && core.as_bytes().get(sep_idx) == Some(&b'.') {
        if let Some(prev_sep) = base_raw.rfind(['-', '_', ' ']) {
            let candidate_tok = &core[prev_sep + 1..];
            let cand_lower = candidate_tok.to_ascii_lowercase();
            let stripped = cand_lower
                .strip_prefix("version")
                .or_else(|| cand_lower.strip_prefix("ver"))
                .or_else(|| cand_lower.strip_prefix('v'));
            if let Some(num_part) = stripped {
                if parse_dotted_nums(num_part).is_some() {
                    actual_base = core[..prev_sep].trim_end_matches(['-', '_', ' ']);
                    actual_tok = candidate_tok;
                }
            } else if parse_dotted_nums(candidate_tok).is_some() {
                actual_base = core[..prev_sep].trim_end_matches(['-', '_', ' ']);
                actual_tok = candidate_tok;
            }
        }
    }

    if actual_base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .count()
        < 2
    {
        return None;
    }

    let tl = actual_tok.to_ascii_lowercase();
    let version_nums = if let Some(num_part) = tl
        .strip_prefix("version")
        .or_else(|| tl.strip_prefix("ver"))
        .or_else(|| tl.strip_prefix('v'))
    {
        // v1, v1.3, v10.0, v2a
        let clean = num_part.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        if clean.is_empty() || num_part.len() - clean.len() > 1 {
            return None;
        }
        parse_dotted_nums(clean)?
    } else if let Some(num_part) = tl.strip_prefix('r') {
        // r1, r2, r12
        if num_part.is_empty()
            || num_part.len() > 3
            || !num_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        vec![num_part.parse::<u32>().ok()?]
    } else if actual_tok.len() == 1 && matches!(actual_tok.as_bytes()[0], b'1'..=b'9') {
        // Plain trailing single digit 1..=9 (e.g., "myproject-2", "SplitMate 3")
        vec![(actual_tok.as_bytes()[0] - b'0') as u32]
    } else if actual_tok.contains('.') {
        // Plain dotted semver like "1.2" or "1.3.0"
        let nums = parse_dotted_nums(actual_tok)?;
        if nums.len() < 2 || nums.iter().any(|&n| n > 999) {
            return None;
        }
        nums
    } else {
        return None;
    };

    let family_key = normalize_family_key(actual_base);
    if family_key.len() < 2 || is_excluded_base(&family_key, actual_base) {
        return None;
    }

    let version_label = match prerelease {
        Some(pre) => format!("{actual_tok}-{pre}"),
        None => actual_tok.to_string(),
    };

    Some(VersionParse {
        family_key,
        family_display: actual_base.to_string(),
        version_label,
        version_nums,
        is_archive,
        archive_ext,
    })
}

/// Scans `target_path`'s parent directory for sibling folders and archive files
/// belonging to the same version family. Returns `None` if `target_path` has no
/// explicit version suffix or has no other family members nearby.
pub fn scan_version_family(target_path: &Path) -> Option<VersionFamily> {
    let target_name = target_path.file_name()?.to_str()?;
    let target_parse = parse_version_family(target_name, target_path.is_dir())?;
    let parent = target_path.parent()?;
    let read_dir = std::fs::read_dir(parent).ok()?;
    let target_norm = target_path
        .to_string_lossy()
        .trim_end_matches('/')
        .to_string();

    let mut members: Vec<VersionFamilyMember> = Vec::new();
    for entry in read_dir.flatten().take(600) {
        let path = entry.path();
        let Ok(name_os) = entry.file_name().into_string() else {
            continue;
        };
        let is_dir = path.is_dir();
        let Some(parsed) = parse_version_family(&name_os, is_dir) else {
            continue;
        };
        if parsed.family_key != target_parse.family_key {
            continue;
        }
        let path_str = path.to_string_lossy().trim_end_matches('/').to_string();
        let size_bytes = if parsed.is_archive {
            entry.metadata().ok().map(|m| m.len())
        } else {
            None
        };
        members.push(VersionFamilyMember {
            is_current: path_str == target_norm,
            name: name_os,
            path: path_str,
            version_label: parsed.version_label,
            version_nums: parsed.version_nums,
            is_archive: parsed.is_archive,
            archive_ext: parsed.archive_ext,
            size_bytes,
        });
    }

    if members.len() < 2 {
        return None;
    }

    // Sort newest version first; folders before matching archives.
    members.sort_by(|a, b| {
        b.version_nums
            .cmp(&a.version_nums)
            .then_with(|| a.is_archive.cmp(&b.is_archive))
            .then_with(|| a.name.cmp(&b.name))
    });

    Some(VersionFamily {
        family_key: target_parse.family_key,
        family_display: target_parse.family_display,
        members,
    })
}

pub const BUILTIN_WIDGET_IDS: &[&str] = &[
    "summary",
    "body",
    "checklist",
    "timer",
    "version_family",
    "status",
    "tags",
    "stats",
    "pinned",
    "review_countdown",
    "quick_links",
    "word_count",
    "last_updated",
];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PeekConfig {
    pub width: f64,
    pub max_height: f64,
    pub font_scale: f64,
    pub corner_radius: f64,
    pub dwell_ms: u64,
    pub show_arrow: bool,
    pub theme: String,
    pub accent_hex: String,
    pub enabled_widgets: Vec<String>,
}

impl Default for PeekConfig {
    fn default() -> Self {
        Self {
            width: 384.0,
            max_height: 316.0,
            font_scale: 1.0,
            corner_radius: 13.0,
            dwell_ms: 600,
            show_arrow: true,
            theme: "auto".to_string(),
            accent_hex: "#D95F1E".to_string(),
            enabled_widgets: vec![
                "summary",
                "body",
                "checklist",
                "version_family",
                "status",
                "tags",
                "stats",
                "pinned",
                "review_countdown",
                "quick_links",
                "last_updated",
            ]
            .into_iter()
            .map(String::from)
            .collect(),
        }
    }
}

impl PeekConfig {
    pub fn clamped(mut self) -> Self {
        self.width = self.width.clamp(280.0, 560.0);
        self.max_height = self.max_height.clamp(160.0, 520.0);
        self.font_scale = self.font_scale.clamp(0.85, 1.35);
        self.corner_radius = self.corner_radius.clamp(6.0, 22.0);
        self.dwell_ms = self.dwell_ms.clamp(200, 1500);
        if !matches!(self.theme.as_str(), "auto" | "light" | "dark") {
            self.theme = "auto".to_string();
        }
        if parse_hex_rgb(&self.accent_hex).is_none() {
            self.accent_hex = "#D95F1E".to_string();
        }
        self
    }

    pub fn has_widget(&self, id: &str) -> bool {
        self.enabled_widgets.iter().any(|w| w == id)
    }
}

pub fn parse_hex_rgb(hex: &str) -> Option<(f64, f64, f64)> {
    let h = hex.trim().trim_start_matches('#');
    if h.len() != 6 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&h[0..2], 16).ok()? as f64 / 255.0;
    let g = u8::from_str_radix(&h[2..4], 16).ok()? as f64 / 255.0;
    let b = u8::from_str_radix(&h[4..6], 16).ok()? as f64 / 255.0;
    Some((r, g, b))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomWidget {
    pub id: String,
    pub name: String,
    pub icon: String,
    pub label: String,
    pub body: String,
    pub enabled: bool,
    pub scope_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSnapshot {
    pub name: String,
    pub path: String,
    pub location: String, // "icloud" | "custom" | "local"
    pub size_bytes: u64,
    pub modified_at: i64,
    pub encrypted: bool,
    pub note_count: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncStatusInfo {
    pub enabled: bool,
    pub provider: String,
    pub sync_dir: Option<String>,
    pub icloud_available: bool,
    pub icloud_path: String,
    pub sync_readable: bool,
    pub sync_writable: bool,
    pub tcc_restricted: bool,
    pub encrypted: bool,
    pub has_session_passphrase: bool,
    pub last_backup_at: Option<i64>,
    pub remote_last_backup_at: Option<i64>,
    pub local_last_backup_at: Option<i64>,
    pub last_sync_pull_at: Option<i64>,
    pub snapshot_count: usize,
    pub local_backup_count: usize,
    pub change_files_synced: usize,
    pub snapshots: Vec<BackupSnapshot>,
    pub activity: Vec<String>,
    pub last_error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checklist_counts_done_and_total() {
        let md = "# Tasks\n- [x] One\n- [ ] Two\n* [X] Three\n- [ ] Four\n";
        assert_eq!(
            parse_checklist_progress(md),
            ChecklistProgress { done: 2, total: 4 }
        );
    }

    #[test]
    fn parses_advanced_filters() {
        let q =
            parse_search_query("invoice tag:client status:active path:Documents before:2026-06-01");
        assert_eq!(q.text, "invoice");
        assert_eq!(q.tags, vec!["client"]);
        assert_eq!(q.status.as_deref(), Some("active"));
        assert_eq!(q.path_contains.as_deref(), Some("Documents"));
        assert_eq!(q.before_date.as_deref(), Some("2026-06-01"));
    }

    #[test]
    fn private_notes_never_mirror_or_index() {
        let note = NoteRecord {
            folder_uid: "u1".into(),
            title: "Secret".into(),
            summary: "Private".into(),
            body_md: "Hidden".into(),
            status: None,
            color: None,
            pinned: false,
            private: true,
            review_at: None,
            created_at: 0,
            updated_at: 0,
        };
        assert!(!may_index_note(&note));
        assert!(!may_mirror_externally(&note));
        assert!(!may_export_plaintext(&note, false));
        assert!(may_export_plaintext(&note, true));
        assert!(render_sidecar(&note, &[]).is_none());
    }

    #[test]
    fn version_family_matches_v_and_single_digit_and_archives() {
        let a = parse_version_family("foldernote-app-v1.3", true).unwrap();
        let b = parse_version_family("foldernote-app-v1.2", true).unwrap();
        let c = parse_version_family("foldernote-app-v1.3.zip", false).unwrap();
        assert_eq!(a.family_key, "foldernote-app");
        assert_eq!(b.family_key, "foldernote-app");
        assert_eq!(c.family_key, "foldernote-app");
        assert_eq!(a.version_nums, vec![1, 3]);
        assert_eq!(b.version_nums, vec![1, 2]);
        assert!(c.is_archive);
        assert_eq!(c.archive_ext.as_deref(), Some("zip"));

        let d = parse_version_family("postmark-offline-v5.tar.gz", false).unwrap();
        assert_eq!(d.family_key, "postmark-offline");
        assert_eq!(d.version_nums, vec![5]);
        assert_eq!(d.archive_ext.as_deref(), Some("tar.gz"));

        let e = parse_version_family("myproject-2", true).unwrap();
        let f = parse_version_family("myproject 9", true).unwrap();
        assert_eq!(e.family_key, "myproject");
        assert_eq!(f.family_key, "myproject");
        assert_eq!(e.version_nums, vec![2]);
        assert_eq!(f.version_nums, vec![9]);

        let g = parse_version_family("FORGE-v10.0-rc1", true).unwrap();
        assert_eq!(g.family_key, "forge");
        assert_eq!(g.version_nums, vec![10, 0]);
        assert_eq!(g.version_label, "v10.0-rc1");
    }

    #[test]
    fn version_family_excludes_untitled_and_unversioned() {
        for bad in [
            "untitled folder",
            "untitled folder 2",
            "untitled-folder-2",
            "Untitled_3.zip",
            "new folder 2",
            "app",
            "ui",
            "component",
            "app ui component",
            "app-ui-component",
            "chrome-extension-main",
            "blueprint-study",
            "my-app-2026",
            "clip-1087619378817551204.mp4",
            "backup 2",
            "folder 3",
        ] {
            let is_dir = !bad.contains('.');
            assert!(
                parse_version_family(bad, is_dir).is_none(),
                "expected None for {bad:?}"
            );
        }
    }

    #[test]
    fn scan_version_family_groups_siblings_and_zips() {
        let root = std::env::temp_dir().join("foldernote_family_scan_test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("foldernote-app-v1.3")).unwrap();
        std::fs::create_dir_all(root.join("foldernote-app-v1.2")).unwrap();
        std::fs::write(root.join("foldernote-app-v1.3.zip"), b"zipbytes").unwrap();
        std::fs::create_dir_all(root.join("untitled folder 2")).unwrap();
        std::fs::create_dir_all(root.join("untitled folder 3")).unwrap();
        std::fs::create_dir_all(root.join("app-ui-component")).unwrap();

        let fam = scan_version_family(&root.join("foldernote-app-v1.3")).unwrap();
        assert_eq!(fam.family_key, "foldernote-app");
        assert_eq!(fam.members.len(), 3);
        assert_eq!(fam.members[0].name, "foldernote-app-v1.3");
        assert!(fam.members[0].is_current);
        assert_eq!(fam.members[1].name, "foldernote-app-v1.3.zip");
        assert!(fam.members[1].is_archive);
        assert_eq!(fam.members[2].name, "foldernote-app-v1.2");

        assert!(scan_version_family(&root.join("untitled folder 2")).is_none());
        assert!(scan_version_family(&root.join("app-ui-component")).is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}
