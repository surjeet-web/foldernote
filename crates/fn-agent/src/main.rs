//! FolderNote background agent daemon (`fn-agent`).
//! Wires `fn-store`, `fn-watch`, `fn-hover`, `fn-ai`, `fn-license`, `scheduler`, and `fn-ipc`.

mod quickview;
mod scheduler;
mod sync_mgr;
mod utcp;

use fn_ai::draft_summary_from_names;
use fn_core::{
    BUILTIN_WIDGET_IDS, CustomWidget, DraftRecord, NoteRecord, PeekConfig, VersionFamily,
    parse_checklist_progress, parse_hex_rgb, scan_version_family,
};
#[cfg(target_os = "macos")]
use fn_hover::macos::{
    MacHoverResolver, MacPanelPeekRenderer, MacQuickNotePanel, PeekStyle, QuickNoteEvent,
    QuickNoteInput, current_cursor_top_left, is_accessibility_trusted, is_finder_element_at,
    pump_appkit_events, resolve_item_at, with_autorelease_pool,
};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use fn_hover::{DwellEvent, DwellTracker, NativePeekRenderer, PeekCardPayload, ScreenPoint};
use fn_ipc::{Request, Response, SearchHit};
use fn_license::{EMBEDDED_PUBKEY, MAX_LICENSES, verify_key_offline};
use fn_store::Store;
use fn_watch::{
    compute_folder_stats, file_id_for_path, now_unix, persistent_volume_uuid, write_sidecar_mirror,
    write_windows_desktop_ini,
};
use scheduler::{DeepLinkAction, parse_url_scheme};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::time::Instant;

#[cfg(target_os = "macos")]
enum PendingPeek {
    Show {
        key: String,
        payload: PeekCardPayload,
        anchor: ScreenPoint,
    },
    Hide,
}

fn normalize_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() && path.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

struct AgentState {
    store: Store,
    support_dir: PathBuf,
    noted_cache: HashSet<String>,
    paused: bool,
    sidecar_enabled: bool,
    native_mirror_enabled: bool,
    exclusions: Vec<String>,
    license_serial: Option<u16>,
    peek_config: PeekConfig,
    peek_config_dirty: bool,
    custom_widgets: Vec<CustomWidget>,
    sync_config: sync_mgr::SyncConfig,
    sync_passphrase: Option<String>,
    #[cfg(target_os = "macos")]
    pending_peek: Option<PendingPeek>,
    #[cfg(target_os = "macos")]
    pending_quick_note: Option<String>,
}

fn load_json_file<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_json_file<T: serde::Serialize>(path: &Path, val: &T) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(val) {
        let _ = std::fs::write(path, text);
    }
}

fn extract_urls(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for tok in text.split_whitespace() {
        let clean = tok.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')' | '[' | ']' | '<' | '>' | ',' | ';' | '"' | '\''
            )
        });
        if (clean.starts_with("https://") || clean.starts_with("http://")) && clean.len() > 10 {
            if !out.contains(&clean.to_string()) {
                out.push(clean.to_string());
                if out.len() >= 5 {
                    break;
                }
            }
        }
    }
    out
}

fn format_relative_age(ts: i64) -> String {
    let now = now_unix();
    let diff = (now - ts).max(0);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        format!("{}h ago", diff / 3600)
    } else {
        format!("{}d ago", diff / 86_400)
    }
}

#[cfg(target_os = "macos")]
fn peek_style_from_config(cfg: &PeekConfig) -> PeekStyle {
    PeekStyle {
        width: cfg.width,
        max_height: cfg.max_height,
        font_scale: cfg.font_scale,
        corner_radius: cfg.corner_radius,
        show_arrow: cfg.show_arrow,
        theme: cfg.theme.clone(),
        accent_rgb: parse_hex_rgb(&cfg.accent_hex),
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

fn format_stats_line(stats: &fn_core::StatsCache) -> String {
    format!("{} items · {}", stats.items, format_bytes(stats.bytes))
}

fn format_family_lines(family: &VersionFamily) -> Vec<String> {
    family
        .members
        .iter()
        .take(12)
        .map(|m| {
            let marker = if m.is_current { "• " } else { "  " };
            if m.is_archive {
                let ext = m.archive_ext.as_deref().unwrap_or("archive");
                let sz = m
                    .size_bytes
                    .map(|b| format!(" · {}", format_bytes(b)))
                    .unwrap_or_default();
                format!("{marker}{}  ({ext}{sz})", m.name)
            } else if m.is_current {
                format!("{marker}{}  (current)", m.name)
            } else {
                format!("{marker}{}", m.name)
            }
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn build_peek_payload(
    key: &str,
    note: NoteRecord,
    tags: Vec<String>,
    stats: Option<fn_core::StatsCache>,
    cfg: &PeekConfig,
    custom_widgets: &[CustomWidget],
) -> PeekCardPayload {
    let show = |id: &str| cfg.has_widget(id);
    let cl = parse_checklist_progress(&note.body_md);
    let task_progress = if show("checklist") && cl.total > 0 {
        Some(format!("✓ {}/{} tasks", cl.done, cl.total))
    } else {
        None
    };
    let body_preview = if show("body") {
        let trimmed = note.body_md.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    } else {
        None
    };
    let (family_label, family_lines) = if show("version_family") {
        match scan_version_family(Path::new(key)) {
            Some(f) => (
                Some(format!("{} ({} items)", f.family_display, f.members.len())),
                format_family_lines(&f),
            ),
            None => (None, Vec::new()),
        }
    } else {
        (None, Vec::new())
    };
    let mut extra_sections: Vec<(String, String)> = Vec::new();
    if show("review_countdown") {
        if let Some(rev) = note.review_at {
            let days = (rev - now_unix()) / 86_400;
            let text = if days < 0 {
                format!("Overdue by {} day(s)", days.abs())
            } else if days == 0 {
                "Due today".to_string()
            } else {
                format!("Due in {days} day(s)")
            };
            extra_sections.push(("Review".to_string(), text));
        }
    }
    if show("quick_links") {
        let urls = extract_urls(&note.body_md);
        if !urls.is_empty() {
            extra_sections.push(("Links".to_string(), urls.join("\n")));
        }
    }
    if show("word_count") {
        let words =
            note.body_md.split_whitespace().count() + note.summary.split_whitespace().count();
        if words > 0 {
            extra_sections.push(("Length".to_string(), format!("{words} words")));
        }
    }
    if show("last_updated") && note.updated_at > 0 {
        extra_sections.push((
            "Last Updated".to_string(),
            format_relative_age(note.updated_at),
        ));
    }
    for cw in custom_widgets.iter().filter(|w| w.enabled) {
        if let Some(scope) = &cw.scope_tag {
            let st = scope.trim();
            if !st.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(st)) {
                continue;
            }
        }
        let heading = if cw.icon.trim().is_empty() {
            cw.label.clone()
        } else {
            format!("{} {}", cw.icon.trim(), cw.label.trim())
        };
        let rendered = cw
            .body
            .replace("{{title}}", &note.title)
            .replace("{{path}}", key)
            .replace("{{status}}", note.status.as_deref().unwrap_or("None"))
            .replace("{{tags}}", &tags.join(", "));
        extra_sections.push((heading, rendered));
    }

    let title = if show("pinned") && note.pinned {
        format!("★ {}", note.title)
    } else {
        note.title
    };
    PeekCardPayload {
        title,
        summary: if show("summary") {
            note.summary
        } else {
            String::new()
        },
        body_preview,
        folder_path: Some(key.to_string()),
        tags: if show("tags") { tags } else { Vec::new() },
        status: if show("status") { note.status } else { None },
        accent_color: note.color,
        task_progress,
        stats_line: if show("stats") {
            stats.as_ref().map(format_stats_line)
        } else {
            None
        },
        family_label,
        family_lines,
        extra_sections,
        image_path: None,
        is_code: false,
        header_prefix: None,
    }
}

/// Target name used for the encrypted-sync passphrase in Windows Credential Manager.
#[cfg(target_os = "windows")]
const SYNC_CRED_TARGET: &str = "FolderNote:sync-passphrase";

impl AgentState {
    fn open(db_path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        let store = Store::open(db_path)?;
        let support_dir = db_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let peek_config: PeekConfig =
            load_json_file::<PeekConfig>(&support_dir.join("peek_config.json"))
                .unwrap_or_default()
                .clamped();
        let custom_widgets: Vec<CustomWidget> =
            load_json_file(&support_dir.join("custom_widgets.json")).unwrap_or_default();
        let sync_config: sync_mgr::SyncConfig =
            load_json_file(&support_dir.join("sync_config.json")).unwrap_or_default();
        let mut noted_cache = HashSet::new();
        for p in store.list_noted_paths()? {
            noted_cache.insert(normalize_path(&p));
            noted_cache.insert(p);
        }
        // Windows: restore the sync passphrase from Credential Manager when
        // encrypted sync was previously configured on this PC.
        #[cfg(target_os = "windows")]
        let sync_passphrase = if sync_config.encrypted {
            fn_store::biometric::credential_load(SYNC_CRED_TARGET)
                .ok()
                .flatten()
        } else {
            None
        };
        #[cfg(not(target_os = "windows"))]
        let sync_passphrase = None;
        Ok(Self {
            store,
            support_dir,
            noted_cache,
            paused: false,
            sidecar_enabled: true,
            native_mirror_enabled: false,
            exclusions: Vec::new(),
            license_serial: None,
            peek_config,
            peek_config_dirty: true,
            custom_widgets,
            sync_config,
            sync_passphrase,
            #[cfg(target_os = "macos")]
            pending_peek: None,
            #[cfg(target_os = "macos")]
            pending_quick_note: None,
        })
    }

    fn local_backup_dir(&self) -> PathBuf {
        self.support_dir.join("backups")
    }

    fn handle(&mut self, req: Request) -> Response {
        match req {
            Request::Ping => Response::Pong {
                version: env!("CARGO_PKG_VERSION").to_string(),
                agent_pid: std::process::id(),
                paused: self.paused,
                noted_count: self.noted_cache.len(),
            },
            Request::HasNote { paths } => Response::NotePresence {
                present: paths.iter().map(|p| self.noted_cache.contains(p)).collect(),
            },
            Request::GetNote {
                path,
                include_private_unlocked,
            } => match self.store.get_note_by_path(&path, include_private_unlocked) {
                Ok(Some((note, tags, stats))) => {
                    let draft = self.store.get_draft(&note.folder_uid).ok().flatten();
                    Response::NoteData {
                        note: Some(note),
                        draft,
                        tags,
                        stats,
                    }
                }
                Ok(None) => Response::NoteData {
                    note: None,
                    draft: None,
                    tags: Vec::new(),
                    stats: None,
                },
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
            Request::SaveNote {
                path,
                volume_uuid,
                title,
                summary,
                body_md,
                status,
                color,
                tags,
                pinned,
                private,
                review_at,
            } => {
                let now = now_unix();
                let vol = if volume_uuid.is_empty() {
                    persistent_volume_uuid(Path::new(&path))
                } else {
                    volume_uuid
                };
                let fid = file_id_for_path(Path::new(&path));
                let uid = match self.store.upsert_folder(&path, &vol, fid.as_deref(), now) {
                    Ok(u) => u,
                    Err(e) => {
                        return Response::Error {
                            message: e.to_string(),
                        };
                    }
                };
                let note = NoteRecord {
                    folder_uid: uid,
                    title,
                    summary,
                    body_md,
                    status,
                    color,
                    pinned,
                    private,
                    review_at,
                    created_at: now,
                    updated_at: now,
                };
                if let Err(e) = self.store.save_note(&note, &tags) {
                    return Response::Error {
                        message: e.to_string(),
                    };
                }
                self.noted_cache.insert(normalize_path(&path));
                self.noted_cache.insert(path.clone());
                let p = Path::new(&path);
                if self.sidecar_enabled && p.is_dir() {
                    let _ = write_sidecar_mirror(p, &note, &tags);
                }
                if self.native_mirror_enabled && cfg!(windows) && p.is_dir() {
                    let _ = write_windows_desktop_ini(p, &note, &self.exclusions);
                }
                if self.sync_config.enabled && self.sync_config.encrypted {
                    if let Some(pw) = self.sync_passphrase.clone() {
                        let local_dir = self.local_backup_dir();
                        match sync_mgr::push_change(
                            &local_dir,
                            &self.sync_config,
                            Some(&pw),
                            &path,
                            &note,
                            &tags,
                        ) {
                            Ok(Some(fname)) => {
                                self.sync_config.change_files_synced += 1;
                                self.sync_config
                                    .push_activity(format!("Synced note update ({fname})"));
                                self.sync_config.last_error = None;
                                save_json_file(
                                    &self.support_dir.join("sync_config.json"),
                                    &self.sync_config,
                                );
                            }
                            Ok(None) => {}
                            Err(e) => {
                                self.sync_config.last_error = Some(e.clone());
                                self.sync_config
                                    .push_activity(format!("Change sync failed: {e}"));
                                save_json_file(
                                    &self.support_dir.join("sync_config.json"),
                                    &self.sync_config,
                                );
                            }
                        }
                    }
                }
                Response::Ack
            }
            Request::SaveDraft {
                path,
                title,
                summary,
                body_md,
            } => {
                let now = now_unix();
                let vol = persistent_volume_uuid(Path::new(&path));
                let fid = file_id_for_path(Path::new(&path));
                let uid = match self.store.upsert_folder(&path, &vol, fid.as_deref(), now) {
                    Ok(u) => u,
                    Err(e) => {
                        return Response::Error {
                            message: e.to_string(),
                        };
                    }
                };
                let draft = DraftRecord {
                    folder_uid: uid,
                    title,
                    summary,
                    body_md,
                    saved_at: now,
                };
                match self.store.save_draft(&draft) {
                    Ok(()) => Response::Ack,
                    Err(e) => Response::Error {
                        message: e.to_string(),
                    },
                }
            }
            Request::DeleteNote { path } => match self.store.delete_note_by_path(&path) {
                Ok(_) => {
                    self.noted_cache.remove(&path);
                    self.noted_cache.remove(&normalize_path(&path));
                    Response::Ack
                }
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
            Request::Search { query, limit } => match self.store.search(&query, limit) {
                Ok(entries) => Response::SearchResults {
                    hits: entries
                        .into_iter()
                        .map(|e| SearchHit {
                            folder_uid: e.folder_uid,
                            path: e.path,
                            title: e.title,
                            summary: e.summary,
                            status: e.status,
                            color: e.color,
                            pinned: e.pinned,
                            tags: e.tags,
                        })
                        .collect(),
                },
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
            Request::ListNotes { tag, status, limit } => {
                let mut q = String::new();
                if let Some(t) = tag {
                    q.push_str(&format!("tag:{t} "));
                }
                if let Some(s) = status {
                    q.push_str(&format!("status:{s} "));
                }
                self.handle(Request::Search { query: q, limit })
            }
            Request::ListOrphans => match self.store.list_folders() {
                Ok(folders) => Response::Orphans {
                    items: folders
                        .into_iter()
                        .filter(|f| !Path::new(&f.path).exists())
                        .map(|f| (f.uid, f.path))
                        .collect(),
                },
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
            Request::HoverStatus => Response::HoverStatus {
                #[cfg(target_os = "macos")]
                accessibility_trusted: fn_hover::macos::is_accessibility_trusted(),
                // Windows has no Accessibility trust prompt; UI Automation works
                // for standard-user Explorer windows out of the box.
                #[cfg(target_os = "windows")]
                accessibility_trusted: true,
                #[cfg(not(any(target_os = "macos", target_os = "windows")))]
                accessibility_trusted: false,
            },
            Request::ActivitySummary => {
                let counts = self.store.count_notes();
                let active = self.store.activity_by_day(14);
                let orphans = self.store.list_folders().map(|folders| {
                    folders
                        .into_iter()
                        .filter(|f| !Path::new(&f.path).exists())
                        .count()
                });
                match (counts, active, orphans) {
                    (Ok((total_notes, private_notes)), Ok(active_days), Ok(orphan_folders)) => {
                        Response::ActivitySummary {
                            total_notes,
                            private_notes,
                            orphan_folders,
                            active_days,
                        }
                    }
                    (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Response::Error {
                        message: e.to_string(),
                    },
                }
            }
            Request::RelinkOrphan {
                folder_uid,
                new_path,
                new_volume_uuid,
            } => {
                let now = now_unix();
                match self
                    .store
                    .relink_folder(&folder_uid, &new_path, &new_volume_uuid, now)
                {
                    Ok(()) => {
                        self.noted_cache.insert(normalize_path(&new_path));
                        self.noted_cache.insert(new_path);
                        Response::Ack
                    }
                    Err(e) => Response::Error {
                        message: e.to_string(),
                    },
                }
            }
            Request::OpenEditor {
                path,
                is_background_click,
            } => {
                eprintln!("[fn-agent] OpenEditor path={path} background={is_background_click}");
                #[cfg(target_os = "macos")]
                {
                    // Open the instant native floating Quick Note panel directly inside fn-agent
                    // instead of spinning up the heavy Tauri WebView dashboard.
                    self.pending_quick_note = Some(path);
                }
                #[cfg(not(target_os = "macos"))]
                {
                    write_pending_open(&path, is_background_click);
                    launch_ui();
                }
                Response::Ack
            }
            Request::ShowPeek {
                path,
                cursor_x,
                cursor_y,
            } => {
                let norm = normalize_path(&path);
                if !self.paused {
                    let key = if self.noted_cache.contains(&norm) {
                        Some(norm.clone())
                    } else if self.noted_cache.contains(&path) {
                        Some(path.clone())
                    } else {
                        None
                    };
                    if let Some(k) = key {
                        eprintln!("[fn-agent] ShowPeek path={k} ({cursor_x},{cursor_y})");
                        #[cfg(target_os = "macos")]
                        if let Ok(Some((note, tags, stats))) =
                            self.store.get_note_by_path(&k, false)
                        {
                            self.pending_peek = Some(PendingPeek::Show {
                                key: k.clone(),
                                payload: build_peek_payload(
                                    &k,
                                    note,
                                    tags,
                                    stats,
                                    &self.peek_config,
                                    &self.custom_widgets,
                                ),
                                anchor: ScreenPoint {
                                    x: cursor_x,
                                    y: cursor_y,
                                },
                            });
                        }
                    } else if Path::new(&norm).is_file() {
                        #[cfg(target_os = "macos")]
                        {
                            let p = PathBuf::from(&norm);
                            if let Ok(Some(qv)) =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    quickview::build_file_peek(&p)
                                }))
                            {
                                eprintln!(
                                    "[fn-agent] ShowPeek quickview={norm} ({cursor_x},{cursor_y})"
                                );
                                self.pending_peek = Some(PendingPeek::Show {
                                    key: norm,
                                    payload: qv,
                                    anchor: ScreenPoint {
                                        x: cursor_x,
                                        y: cursor_y,
                                    },
                                });
                            }
                        }
                    }
                }
                Response::Ack
            }
            Request::HidePeek => {
                #[cfg(target_os = "macos")]
                {
                    self.pending_peek = Some(PendingPeek::Hide);
                }
                Response::Ack
            }
            Request::SetPaused { paused } => {
                self.paused = paused;
                Response::Ack
            }
            Request::ComputeStats { path } => {
                let now = now_unix();
                let vol = persistent_volume_uuid(Path::new(&path));
                let fid = file_id_for_path(Path::new(&path));
                let uid = match self.store.upsert_folder(&path, &vol, fid.as_deref(), now) {
                    Ok(u) => u,
                    Err(e) => {
                        return Response::Error {
                            message: e.to_string(),
                        };
                    }
                };
                let stats = compute_folder_stats(&uid, Path::new(&path), &self.exclusions);
                let _ = self.store.put_stats(&stats);
                Response::StatsData { stats }
            }
            Request::ExportAll {
                format,
                include_private,
            } => match self.store.export_all(&format, include_private) {
                Ok(content) => Response::ExportData { format, content },
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
            Request::DraftAssist { path } => {
                let res = draft_summary_from_names(Path::new(&path), &self.exclusions);
                Response::DraftSuggestion {
                    summary: res.summary,
                    model_used: res.model_used,
                }
            }
            Request::ActivateLicense { key } => match verify_key_offline(&key, &EMBEDDED_PUBKEY) {
                Ok(v) => {
                    self.license_serial = Some(v.serial);
                    Response::LicenseInfo {
                        activated: true,
                        serial: Some(v.serial),
                        max_licenses: MAX_LICENSES,
                    }
                }
                Err(e) => Response::Error {
                    message: e.to_string(),
                },
            },
            Request::LicenseStatus => Response::LicenseInfo {
                activated: self.license_serial.is_some(),
                serial: self.license_serial,
                max_licenses: MAX_LICENSES,
            },
            Request::GetVersionFamily { path } => Response::VersionFamilyData {
                family: scan_version_family(Path::new(&path)),
            },
            Request::GetPeekConfig => Response::PeekConfigData {
                config: self.peek_config.clone(),
            },
            Request::SetPeekConfig { config } => {
                let clean = config.clamped();
                save_json_file(&self.support_dir.join("peek_config.json"), &clean);
                self.peek_config = clean.clone();
                self.peek_config_dirty = true;
                Response::PeekConfigData { config: clean }
            }
            Request::ListWidgets => Response::WidgetsData {
                builtin: BUILTIN_WIDGET_IDS.iter().map(|s| s.to_string()).collect(),
                custom: self.custom_widgets.clone(),
            },
            Request::UpsertWidget { widget } => {
                if widget.id.trim().is_empty() {
                    return Response::Error {
                        message: "widget id is required".to_string(),
                    };
                }
                if let Some(pos) = self.custom_widgets.iter().position(|w| w.id == widget.id) {
                    self.custom_widgets[pos] = widget;
                } else {
                    self.custom_widgets.push(widget);
                }
                save_json_file(
                    &self.support_dir.join("custom_widgets.json"),
                    &self.custom_widgets,
                );
                Response::WidgetsData {
                    builtin: BUILTIN_WIDGET_IDS.iter().map(|s| s.to_string()).collect(),
                    custom: self.custom_widgets.clone(),
                }
            }
            Request::DeleteWidget { id } => {
                self.custom_widgets.retain(|w| w.id != id);
                save_json_file(
                    &self.support_dir.join("custom_widgets.json"),
                    &self.custom_widgets,
                );
                Response::WidgetsData {
                    builtin: BUILTIN_WIDGET_IDS.iter().map(|s| s.to_string()).collect(),
                    custom: self.custom_widgets.clone(),
                }
            }
            Request::GetSyncStatus => Response::SyncStatus {
                status: sync_mgr::build_status(
                    &self.sync_config,
                    &self.local_backup_dir(),
                    self.sync_passphrase.is_some(),
                ),
            },
            Request::ConfigureSync {
                enabled,
                provider,
                custom_dir,
                passphrase,
            } => {
                let norm_provider = match provider.to_lowercase().as_str() {
                    "icloud" => "icloud".to_string(),
                    "custom" => "custom".to_string(),
                    _ => "off".to_string(),
                };
                self.sync_config.enabled = enabled && norm_provider != "off";
                self.sync_config.provider = norm_provider;
                self.sync_config.custom_dir = custom_dir.filter(|s| !s.trim().is_empty());
                if let Some(pw) = passphrase {
                    if pw.trim().is_empty() {
                        self.sync_passphrase = None;
                        self.sync_config.encrypted = false;
                        #[cfg(target_os = "windows")]
                        {
                            let _ = fn_store::biometric::credential_delete(SYNC_CRED_TARGET);
                        }
                    } else {
                        #[cfg(target_os = "windows")]
                        {
                            if let Err(e) =
                                fn_store::biometric::credential_store(SYNC_CRED_TARGET, &pw)
                            {
                                eprintln!("[fn-agent] Credential Manager store failed: {e}");
                            }
                        }
                        self.sync_passphrase = Some(pw);
                        self.sync_config.encrypted = true;
                    }
                }
                self.sync_config.last_error = None;
                if self.sync_config.enabled {
                    if let Some(dir) = sync_mgr::effective_sync_dir(&self.sync_config) {
                        if let Err(e) = std::fs::create_dir_all(dir.join("backups")) {
                            let msg = format!(
                                "Cannot access {} ({e}). On macOS, grant Full Disk Access or pick a custom folder.",
                                dir.display()
                            );
                            self.sync_config.last_error = Some(msg.clone());
                            self.sync_config
                                .push_activity(format!("Connect failed: {e}"));
                            save_json_file(
                                &self.support_dir.join("sync_config.json"),
                                &self.sync_config,
                            );
                            return Response::Error { message: msg };
                        }
                        self.sync_config.push_activity(format!(
                            "Connected {} sync ({})",
                            self.sync_config.provider,
                            dir.display()
                        ));
                    }
                } else {
                    self.sync_config
                        .push_activity("Cloud sync paused (local backups remain active)");
                }
                save_json_file(
                    &self.support_dir.join("sync_config.json"),
                    &self.sync_config,
                );
                Response::SyncStatus {
                    status: sync_mgr::build_status(
                        &self.sync_config,
                        &self.local_backup_dir(),
                        self.sync_passphrase.is_some(),
                    ),
                }
            }
            Request::BackupNow { include_private } => {
                let pw = self.sync_passphrase.clone();
                let local_dir = self.local_backup_dir();
                match sync_mgr::perform_backup(
                    &self.store,
                    &local_dir,
                    &self.sync_config,
                    pw.as_deref(),
                    include_private,
                ) {
                    Ok((path, snapshot_count, notes_saved, size_bytes)) => {
                        let now = now_unix();
                        self.sync_config.last_backup_at = Some(now);
                        self.sync_config.local_last_backup_at = Some(now);
                        if self.sync_config.enabled {
                            self.sync_config.remote_last_backup_at = Some(now);
                        }
                        self.sync_config.last_error = None;
                        let target_label = if self.sync_config.enabled {
                            self.sync_config.provider.as_str()
                        } else {
                            "local mirror"
                        };
                        self.sync_config.push_activity(format!(
                            "Backed up {notes_saved} note(s) ({}) → {target_label}",
                            format_bytes(size_bytes)
                        ));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::BackupResult {
                            path,
                            snapshot_count,
                            notes_saved,
                        }
                    }
                    Err(e) => {
                        self.sync_config.last_error = Some(e.clone());
                        self.sync_config
                            .push_activity(format!("Backup failed: {e}"));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::Error { message: e }
                    }
                }
            }
            Request::SyncNow { include_private } => {
                let pw = self.sync_passphrase.clone();
                let local_dir = self.local_backup_dir();
                let mut pulled = 0usize;
                if self.sync_config.enabled && pw.is_some() {
                    match sync_mgr::pull_changes(
                        &mut self.store,
                        &local_dir,
                        &self.sync_config,
                        pw.as_deref(),
                    ) {
                        Ok(n) => {
                            pulled = n;
                            self.sync_config.last_sync_pull_at = Some(now_unix());
                            if n > 0 {
                                if let Ok(paths) = self.store.list_noted_paths() {
                                    self.noted_cache.clear();
                                    for p in paths {
                                        self.noted_cache.insert(normalize_path(&p));
                                        self.noted_cache.insert(p);
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            self.sync_config.push_activity(format!("Pull failed: {e}"));
                        }
                    }
                }
                match sync_mgr::perform_backup(
                    &self.store,
                    &local_dir,
                    &self.sync_config,
                    pw.as_deref(),
                    include_private,
                ) {
                    Ok((_path, _count, notes_saved, size_bytes)) => {
                        let now = now_unix();
                        self.sync_config.last_backup_at = Some(now);
                        self.sync_config.local_last_backup_at = Some(now);
                        if self.sync_config.enabled {
                            self.sync_config.remote_last_backup_at = Some(now);
                        }
                        self.sync_config.last_error = None;
                        let target_label = if self.sync_config.enabled {
                            self.sync_config.provider.as_str()
                        } else {
                            "local mirror"
                        };
                        self.sync_config.push_activity(format!(
                            "Sync complete: pulled {pulled}, backed up {notes_saved} ({}) → {target_label}",
                            format_bytes(size_bytes)
                        ));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::SyncStatus {
                            status: sync_mgr::build_status(
                                &self.sync_config,
                                &local_dir,
                                self.sync_passphrase.is_some(),
                            ),
                        }
                    }
                    Err(e) => {
                        self.sync_config.last_error = Some(e.clone());
                        self.sync_config.push_activity(format!("Sync failed: {e}"));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::Error { message: e }
                    }
                }
            }
            Request::RestoreLatest { passphrase } => {
                let pw = passphrase.or_else(|| self.sync_passphrase.clone());
                let local_dir = self.local_backup_dir();
                match sync_mgr::restore_latest(
                    &mut self.store,
                    &local_dir,
                    &self.sync_config,
                    pw.as_deref(),
                ) {
                    Ok((restored, source)) => {
                        if let Ok(paths) = self.store.list_noted_paths() {
                            self.noted_cache.clear();
                            for p in paths {
                                self.noted_cache.insert(normalize_path(&p));
                                self.noted_cache.insert(p);
                            }
                        }
                        let fname = Path::new(&source)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&source);
                        self.sync_config
                            .push_activity(format!("Restored {restored} note(s) from {fname}"));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::RestoreResult { restored, source }
                    }
                    Err(e) => {
                        self.sync_config
                            .push_activity(format!("Restore failed: {e}"));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::Error { message: e }
                    }
                }
            }
            Request::RestoreSnapshot { path, passphrase } => {
                let pw = passphrase.or_else(|| self.sync_passphrase.clone());
                match sync_mgr::restore_from_path(&mut self.store, Path::new(&path), pw.as_deref())
                {
                    Ok((restored, source)) => {
                        if let Ok(paths) = self.store.list_noted_paths() {
                            self.noted_cache.clear();
                            for p in paths {
                                self.noted_cache.insert(normalize_path(&p));
                                self.noted_cache.insert(p);
                            }
                        }
                        let fname = Path::new(&source)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or(&source);
                        self.sync_config
                            .push_activity(format!("Restored {restored} note(s) from {fname}"));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::RestoreResult { restored, source }
                    }
                    Err(e) => {
                        self.sync_config
                            .push_activity(format!("Restore failed: {e}"));
                        save_json_file(
                            &self.support_dir.join("sync_config.json"),
                            &self.sync_config,
                        );
                        Response::Error { message: e }
                    }
                }
            }
            Request::HandleUrl { url } => match parse_url_scheme(&url) {
                Some(DeepLinkAction::Edit { path }) => self.handle(Request::OpenEditor {
                    path,
                    is_background_click: false,
                }),
                Some(DeepLinkAction::Search { query }) => {
                    self.handle(Request::Search { query, limit: 25 })
                }
                Some(DeepLinkAction::Open { uid }) => {
                    eprintln!("[fn-agent] Open uid={uid}");
                    Response::Ack
                }
                None => Response::Error {
                    message: format!("invalid foldernote:// URL: {url}"),
                },
            },
        }
    }
}

fn macos_group_dir() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let home = std::env::var("HOME").ok()?;
        Some(PathBuf::from(home).join("Library/Group Containers/group.com.foldernote.shared"))
    } else {
        None
    }
}

fn pending_open_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if let Some(dir) = macos_group_dir() {
        paths.push(dir.join("pending-open.json"));
    }
    if cfg!(unix) {
        paths.push(PathBuf::from("/tmp/foldernote-pending-open.json"));
    } else {
        paths.push(std::env::temp_dir().join("foldernote-pending-open.json"));
    }
    paths
}

fn server_socket_paths(primary: &str) -> Vec<String> {
    let mut paths = vec![primary.to_string()];
    if let Some(dir) = macos_group_dir() {
        let _ = std::fs::create_dir_all(&dir);
        let group_sock = dir.join("foldernote.sock").to_string_lossy().to_string();
        if group_sock != primary {
            paths.push(group_sock);
        }
    }
    paths
}

fn write_pending_open(path: &str, is_background_click: bool) {
    if let Ok(payload) = serde_json::to_string(&serde_json::json!({
        "path": path,
        "is_background_click": is_background_click,
    })) {
        for pending in pending_open_paths() {
            if let Some(parent) = pending.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&pending, &payload);
        }
    }
}

/// Polls the cursor while hovering Finder, shows a native Dark/Light-aware
/// scrollable Peek Card when dwelling on an annotated folder, and hosts the
/// instant native floating Quick Note panel when right-clicking a folder.
#[cfg(target_os = "macos")]
fn run_hover_loop(state: Arc<Mutex<AgentState>>) {
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFRunLoopDefaultMode: *const std::os::raw::c_void;
        fn CFRunLoopRunInMode(
            mode: *const std::os::raw::c_void,
            seconds: f64,
            return_after_source_handled: bool,
        ) -> i32;
    }
    fn_hover::macos::ensure_ns_application();
    let resolver = MacHoverResolver::new();
    let renderer = MacPanelPeekRenderer::new();
    let quick_note = MacQuickNotePanel::new();
    let mut tracker = DwellTracker::default();
    let mut shown_for: Option<String> = None;
    let mut qn_close_at: Option<Instant> = None;
    let debug_log = |line: &str| {
        use std::io::Write as _;
        const LOG_PATH: &str = "/tmp/foldernote-hover.log";
        if let Ok(meta) = std::fs::metadata(LOG_PATH) {
            if meta.len() > 131_072 {
                let _ = std::fs::write(LOG_PATH, "hover loop log rotated\n");
            }
        }
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(LOG_PATH)
        {
            let _ = writeln!(f, "{line}");
        }
    };
    let _ = std::fs::write("/tmp/foldernote-hover.log", "hover loop started\n");
    let mut last_sig = String::new();
    let mut last_ax_dump = Instant::now() - std::time::Duration::from_secs(10);
    let mut ipc_pinned = false;

    loop {
        with_autorelease_pool(|| {
            renderer.tick_animations();

            // Apply any live Peek Card customization changes pushed via UI/IPC.
            if let Ok(mut st) = state.lock() {
                if st.peek_config_dirty {
                    st.peek_config_dirty = false;
                    let cfg = st.peek_config.clone();
                    renderer.set_style(peek_style_from_config(&cfg));
                    tracker.set_delay(std::time::Duration::from_millis(cfg.dwell_ms));
                }
            }

            // Auto-close Quick Note panel cleanly after Save/Delete feedback moment.
            if let Some(deadline) = qn_close_at {
                if Instant::now() >= deadline {
                    qn_close_at = None;
                    quick_note.close();
                }
            }

            // Open native Quick Note floating panel requested via right-click IPC.
            let qn_req = state
                .lock()
                .ok()
                .and_then(|mut st| st.pending_quick_note.take());
            if let Some(raw_path) = qn_req {
                let norm = normalize_path(&raw_path);
                let anchor = current_cursor_top_left();
                let input = {
                    let st = state.lock().ok();
                    if let Some(st) = st {
                        let key = if st.noted_cache.contains(&norm) {
                            norm.clone()
                        } else {
                            raw_path.clone()
                        };
                        let existing = st.store.get_note_by_path(&key, true).ok().flatten();
                        let folder_stats = if Path::new(&key).is_dir() {
                            Some(compute_folder_stats("tmp", Path::new(&key), &st.exclusions))
                        } else {
                            None
                        };
                        let fam = scan_version_family(Path::new(&key));
                        let stats_line = match (&folder_stats, &fam) {
                            (Some(s), Some(f)) => Some(format!(
                                "{} · {} versions",
                                format_stats_line(s),
                                f.members.len()
                            )),
                            (Some(s), None) => Some(format_stats_line(s)),
                            (None, Some(f)) => Some(format!("{} versions", f.members.len())),
                            (None, None) => None,
                        };
                        if let Some((note, tags, _)) = existing {
                            let cl = parse_checklist_progress(&note.body_md);
                            let checklist_line = if cl.total > 0 {
                                Some(format!("✓ {}/{} tasks", cl.done, cl.total))
                            } else {
                                None
                            };
                            QuickNoteInput {
                                path: key,
                                title: note.title,
                                summary: note.summary,
                                body_md: note.body_md,
                                status: note.status,
                                tags,
                                exists: true,
                                stats_line,
                                checklist_line,
                                anchor,
                            }
                        } else {
                            let default_title = Path::new(&norm)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Folder")
                                .to_string();
                            QuickNoteInput {
                                path: norm,
                                title: default_title,
                                summary: String::new(),
                                body_md: String::new(),
                                status: Some("Active".to_string()),
                                tags: Vec::new(),
                                exists: false,
                                stats_line,
                                checklist_line: None,
                                anchor,
                            }
                        }
                    } else {
                        QuickNoteInput {
                            path: norm,
                            title: String::new(),
                            summary: String::new(),
                            body_md: String::new(),
                            status: Some("Active".to_string()),
                            tags: Vec::new(),
                            exists: false,
                            stats_line: None,
                            checklist_line: None,
                            anchor,
                        }
                    }
                };
                if shown_for.take().is_some() {
                    renderer.hide();
                }
                ipc_pinned = false;
                qn_close_at = None;
                quick_note.open(&input);
                debug_log(&format!("OPEN Quick Note panel for {}", input.path));
            }

            // Drain actions clicked or keyed inside the Quick Note panel.
            for ev in quick_note.drain_events() {
                match ev {
                    QuickNoteEvent::Save {
                        path,
                        title,
                        summary,
                        body_md,
                        status,
                        tags,
                    } => {
                        let resp = state.lock().ok().map(|mut st| {
                            st.handle(Request::SaveNote {
                                path: path.clone(),
                                volume_uuid: String::new(),
                                title,
                                summary,
                                body_md,
                                status,
                                color: None,
                                tags,
                                pinned: false,
                                private: false,
                                review_at: None,
                            })
                        });
                        match resp {
                            Some(Response::Ack) => {
                                quick_note.set_feedback("✓ Saved! Closing…", false);
                                qn_close_at =
                                    Some(Instant::now() + std::time::Duration::from_millis(450));
                                debug_log(&format!("QUICK NOTE saved {}", path));
                            }
                            Some(Response::Error { message }) => {
                                quick_note.set_feedback(&format!("Save failed: {message}"), true);
                            }
                            _ => {
                                quick_note.set_feedback("Save failed: agent unavailable", true);
                            }
                        }
                    }
                    QuickNoteEvent::Delete { path } => {
                        let resp = state
                            .lock()
                            .ok()
                            .map(|mut st| st.handle(Request::DeleteNote { path: path.clone() }));
                        match resp {
                            Some(Response::Ack) => {
                                quick_note.set_feedback("Deleted. Closing…", false);
                                qn_close_at =
                                    Some(Instant::now() + std::time::Duration::from_millis(350));
                                debug_log(&format!("QUICK NOTE deleted {}", path));
                            }
                            Some(Response::Error { message }) => {
                                quick_note.set_feedback(&format!("Delete failed: {message}"), true);
                            }
                            _ => {
                                quick_note.set_feedback("Delete failed: agent unavailable", true);
                            }
                        }
                    }
                    QuickNoteEvent::CopyPath { path } => {
                        MacQuickNotePanel::copy_to_clipboard(&path);
                        quick_note.set_feedback("✓ Folder path copied to clipboard", false);
                    }
                    QuickNoteEvent::OpenFull { path } => {
                        write_pending_open(&path, false);
                        launch_ui();
                        qn_close_at = None;
                        quick_note.close();
                    }
                    QuickNoteEvent::Cancel => {
                        qn_close_at = None;
                        quick_note.close();
                    }
                }
            }

            let pending = state.lock().ok().and_then(|mut st| st.pending_peek.take());
            if let Some(cmd) = pending {
                match cmd {
                    PendingPeek::Show {
                        key,
                        payload,
                        anchor,
                    } => {
                        renderer.show(&payload, anchor);
                        debug_log(&format!(
                            "IPC SHOW panel for {} at anchor=({},{})",
                            key, anchor.x, anchor.y
                        ));
                        shown_for = Some(key);
                        ipc_pinned = true;
                    }
                    PendingPeek::Hide => {
                        renderer.hide();
                        shown_for = None;
                        ipc_pinned = false;
                        debug_log("IPC HIDE panel");
                    }
                }
            }

            // While the Quick Note editor is open, suppress hover Peek Card updates.
            if quick_note.is_visible() {
                return;
            }

            let mut active = false;
            let trusted = is_accessibility_trusted();
            let point_opt = if trusted {
                current_cursor_top_left()
            } else {
                None
            };

            // Keep scrollable Peek Card open while the pointer moves over it to scroll.
            if let Some(point) = point_opt {
                if shown_for.is_some() && renderer.is_cursor_inside(point, 20.0) {
                    return;
                }
            }

            let over_finder = point_opt.map(|p| is_finder_element_at(p)).unwrap_or(false);
            if trusted && over_finder {
                if let Some(point) = point_opt {
                    let _ = &resolver;
                    let resolved = resolve_item_at(point);
                    if let Some(item) = resolved {
                        let raw = item.path.to_string_lossy().to_string();
                        let normalized = normalize_path(&raw);
                        let is_file = item.path.is_file();
                        let lookup: Option<(PeekCardPayload, String)> = (|| {
                            let st = state.lock().ok()?;
                            if st.paused {
                                return None;
                            }
                            if let Some(key) = if st.noted_cache.contains(&normalized) {
                                Some(normalized.clone())
                            } else if st.noted_cache.contains(&raw) {
                                Some(raw.clone())
                            } else {
                                None
                            } {
                                let (note, tags, stats) =
                                    st.store.get_note_by_path(&key, false).ok()??;
                                return Some((
                                    build_peek_payload(
                                        &key,
                                        note,
                                        tags,
                                        stats,
                                        &st.peek_config,
                                        &st.custom_widgets,
                                    ),
                                    key,
                                ));
                            }
                            // Instant Quick View for images, .svg, .txt, .md, .html, ALL code files & .zip archives!
                            if is_file {
                                let p = item.path.clone();
                                if let Ok(Some(qv)) =
                                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                        quickview::build_file_peek(&p)
                                    }))
                                {
                                    return Some((qv, normalized.clone()));
                                }
                            }
                            // Even without a direct note, if this folder belongs to a version family
                            // (e.g. foldernote-app-v1.2 alongside v1.3 / v1.3.zip), show the family card.
                            let fam = scan_version_family(Path::new(&normalized))?;
                            let family_lines = format_family_lines(&fam);
                            let mut inherited_summary = String::new();
                            let mut inherited_status = None;
                            let mut inherited_tags = Vec::new();
                            for m in &fam.members {
                                if !m.is_archive && st.noted_cache.contains(&m.path) {
                                    if let Ok(Some((note, tags, _))) =
                                        st.store.get_note_by_path(&m.path, false)
                                    {
                                        if !note.summary.trim().is_empty() {
                                            inherited_summary = format!(
                                                "{} (from {})",
                                                note.summary.trim(),
                                                m.version_label
                                            );
                                        }
                                        inherited_status = note.status;
                                        inherited_tags = tags;
                                        break;
                                    }
                                }
                            }
                            Some((
                                PeekCardPayload {
                                    title: Path::new(&normalized)
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(&fam.family_display)
                                        .to_string(),
                                    summary: inherited_summary,
                                    body_preview: None,
                                    folder_path: Some(normalized.clone()),
                                    tags: inherited_tags,
                                    status: inherited_status,
                                    accent_color: None,
                                    task_progress: None,
                                    stats_line: None,
                                    family_label: Some(format!(
                                        "{} ({} items)",
                                        fam.family_display,
                                        fam.members.len()
                                    )),
                                    family_lines,
                                    extra_sections: Vec::new(),
                                    image_path: None,
                                    is_code: false,
                                    header_prefix: Some("Family: ".to_string()),
                                },
                                normalized.clone(),
                            ))
                        })(
                        );
                        let sig = format!(
                            "over_finder=true view={} point=({},{}) item={} file={} noted_and_found={}",
                            item.view_hint,
                            point.x,
                            point.y,
                            normalized,
                            is_file,
                            lookup.is_some()
                        );
                        if sig != last_sig {
                            debug_log(&sig);
                            last_sig = sig;
                        }
                        if let Some((payload, key)) = lookup {
                            active = true;
                            ipc_pinned = false;
                            match tracker.update(point, Instant::now()) {
                                DwellEvent::Triggered(anchor) => {
                                    if shown_for.as_deref() != Some(key.as_str()) {
                                        renderer.show(&payload, anchor);
                                        debug_log(&format!(
                                            "SHOW panel for {} at anchor=({},{})",
                                            key, anchor.x, anchor.y
                                        ));
                                        shown_for = Some(key);
                                    }
                                }
                                DwellEvent::Cancelled => {
                                    renderer.hide();
                                    shown_for = None;
                                }
                                DwellEvent::None => {}
                            }
                        }
                    } else if last_ax_dump.elapsed() >= std::time::Duration::from_millis(1200) {
                        last_ax_dump = Instant::now();
                        let sig = format!(
                            "over_finder=true point=({},{}) resolved=NONE ax: {}",
                            point.x,
                            point.y,
                            fn_hover::macos::debug_element_at(point)
                        );
                        if sig != last_sig {
                            debug_log(&sig);
                            last_sig = sig;
                        }
                    }
                }
            } else {
                let sig = format!("trusted={trusted} over_finder={over_finder}");
                if sig != last_sig {
                    debug_log(&sig);
                    last_sig = sig;
                }
            }
            if !active && !ipc_pinned {
                tracker.cancel();
                if shown_for.take().is_some() {
                    renderer.hide();
                    debug_log("HIDE panel");
                }
            }
        });
        pump_appkit_events();
        unsafe {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.06, false);
        }
    }
}

/// Launches the FolderNote.app bundle that contains this agent, if any.
fn launch_ui() {
    #[cfg(target_os = "macos")]
    {
        if let Ok(exe) = std::env::current_exe() {
            // .../FolderNote.app/Contents/MacOS/fn-agent -> .../FolderNote.app
            if let Some(app_bundle) = exe
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
            {
                if app_bundle.extension().and_then(|s| s.to_str()) == Some("app") {
                    let _ = std::process::Command::new("/usr/bin/open")
                        .arg(app_bundle)
                        .spawn();
                }
            }
        }
    }
}

/// Windows hover loop: polls the cursor with `GetCursorPos`, resolves the
/// Explorer folder under it through Shell COM + UI Automation, and shows the
/// native layered non-activating Peek Card after the configured dwell delay.
#[cfg(target_os = "windows")]
fn run_hover_loop(state: Arc<Mutex<AgentState>>) {
    use fn_hover::HoverResolver;
    use fn_hover::windows::{
        WinHoverResolver, WinLayeredPeekRenderer, current_cursor_top_left,
        enable_per_monitor_dpi_awareness, escape_pressed,
    };
    let _ = enable_per_monitor_dpi_awareness();
    let resolver = WinHoverResolver::new();
    let renderer = WinLayeredPeekRenderer::new();
    let mut tracker = DwellTracker::default();
    let mut shown_for: Option<String> = None;

    loop {
        std::thread::sleep(std::time::Duration::from_millis(45));

        if escape_pressed() {
            tracker.cancel();
            if shown_for.take().is_some() {
                renderer.hide();
            }
            continue;
        }

        // Apply live Peek Card customisation changes pushed via UI/IPC.
        let dwell_ms = if let Ok(mut st) = state.lock() {
            if st.peek_config_dirty {
                st.peek_config_dirty = false;
                tracker.set_delay(std::time::Duration::from_millis(st.peek_config.dwell_ms));
            }
            st.peek_config.dwell_ms
        } else {
            600
        };
        let _ = dwell_ms;

        let Some(point) = current_cursor_top_left() else {
            continue;
        };
        if !resolver.is_file_manager_frontmost() {
            tracker.cancel();
            if shown_for.take().is_some() {
                renderer.hide();
            }
            continue;
        }
        let Some(folder) = resolver.resolve_folder_at(point) else {
            tracker.cancel();
            if shown_for.take().is_some() {
                renderer.hide();
            }
            continue;
        };
        let key = normalize_path(&folder.path.to_string_lossy());
        let (note_payload, dwell) = {
            let Ok(st) = state.lock() else { continue };
            let payload =
                if st.noted_cache.contains(&key)
                    || st
                        .noted_cache
                        .contains(&folder.path.to_string_lossy().to_string())
                {
                    st.store.get_note_by_path(&key, false).ok().flatten().map(
                        |(note, tags, stats)| {
                            build_peek_payload(
                                &key,
                                note,
                                tags,
                                stats,
                                &st.peek_config,
                                &st.custom_widgets,
                            )
                        },
                    )
                } else {
                    None
                };
            (
                payload,
                std::time::Duration::from_millis(st.peek_config.dwell_ms),
            )
        };
        tracker.set_delay(dwell);

        match tracker.update(point, Instant::now()) {
            DwellEvent::Triggered(anchor) => {
                if let Some(payload) = note_payload {
                    if shown_for.as_deref() != Some(key.as_str()) {
                        renderer.show(&payload, anchor);
                        shown_for = Some(key);
                    }
                }
            }
            DwellEvent::Cancelled => {
                if shown_for.take().is_some() {
                    renderer.hide();
                }
            }
            DwellEvent::None => {}
        }
    }
}

fn serve_stream<S: Read + Write>(mut stream: S, state: Arc<Mutex<AgentState>>) {
    loop {
        let payload = match fn_ipc::read_raw_frame(&mut stream) {
            Ok(p) => p,
            Err(_) => break,
        };
        let (id, req) = match fn_ipc::decode_request(&payload) {
            Ok(v) => v,
            Err(e) => {
                // Malformed / unsupported request: answer with a structured
                // error envelope, then close this connection.
                if let Ok(frame) = fn_ipc::encode_response(0, Err(e.to_payload())) {
                    let _ = fn_ipc::write_raw_frame(&mut stream, &frame);
                }
                break;
            }
        };
        let resp = match state.lock() {
            Ok(mut guard) => guard.handle(req),
            Err(_) => Response::Error {
                message: "agent state poisoned".into(),
            },
        };
        let frame = match fn_ipc::encode_response(id, Ok(resp)) {
            Ok(f) => f,
            Err(_) => break,
        };
        if fn_ipc::write_raw_frame(&mut stream, &frame).is_err() {
            break;
        }
    }
}
#[cfg(unix)]
fn run_server(socket_path: &str, state: Arc<Mutex<AgentState>>) -> std::io::Result<()> {
    use std::os::unix::net::UnixListener;
    let _ = std::fs::remove_file(socket_path);
    let listener = UnixListener::bind(socket_path)?;
    eprintln!("[fn-agent] listening on Unix socket: {socket_path}");
    for stream in listener.incoming().flatten() {
        let st = Arc::clone(&state);
        std::thread::spawn(move || serve_stream(stream, st));
    }
    Ok(())
}

#[cfg(windows)]
fn run_server(pipe_name: &str, state: Arc<Mutex<AgentState>>) -> std::io::Result<()> {
    eprintln!("[fn-agent] listening on Windows named pipe: {pipe_name}");
    loop {
        match fn_ipc::win_pipe::NamedPipeStream::accept(pipe_name) {
            Ok(stream) => {
                let st = Arc::clone(&state);
                std::thread::spawn(move || serve_stream(stream, st));
            }
            Err(e) => {
                eprintln!("[fn-agent] pipe accept error: {e}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut db_path = PathBuf::from("foldernote.db");
    let mut socket_path = if cfg!(windows) {
        fn_ipc::WINDOWS_NAMED_PIPE.to_string()
    } else {
        "/tmp/foldernote.sock".to_string()
    };

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--db" if i + 1 < args.len() => {
                db_path = PathBuf::from(&args[i + 1]);
                i += 1;
            }
            "--socket" if i + 1 < args.len() => {
                socket_path = args[i + 1].clone();
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }

    let state = match AgentState::open(&db_path) {
        Ok(s) => Arc::new(Mutex::new(s)),
        Err(e) => {
            eprintln!("[fn-agent] failed to open DB {}: {e}", db_path.display());
            std::process::exit(1);
        }
    };
    let mut server_threads = Vec::new();
    for sock in server_socket_paths(&socket_path) {
        let st = Arc::clone(&state);
        let sock_for_log = sock.clone();
        server_threads.push(std::thread::spawn(move || {
            if let Err(e) = run_server(&sock, st) {
                eprintln!("[fn-agent] server error on {sock_for_log}: {e}");
            }
        }));
    }
    {
        let st = Arc::clone(&state);
        std::thread::spawn(move || utcp::serve(st));
    }
    {
        // Automatic rolling daily backup thread (local safety mirror + user's iCloud Drive when connected).
        let st = Arc::clone(&state);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(10));
            loop {
                {
                    if let Ok(mut guard) = st.lock() {
                        let stamp = sync_mgr::today_stamp();
                        let local_today = guard
                            .local_backup_dir()
                            .join(format!("foldernote-{stamp}.db"));
                        let needs_remote = guard.sync_config.enabled
                            && guard
                                .sync_config
                                .last_backup_at
                                .map(|ts| now_unix() - ts >= 21_600)
                                .unwrap_or(true);
                        if !local_today.exists() || needs_remote {
                            let pw = guard.sync_passphrase.clone();
                            let local_dir = guard.local_backup_dir();
                            let sync_cfg_snapshot = guard.sync_config.clone();
                            if sync_cfg_snapshot.enabled && pw.is_some() {
                                if let Ok(pulled) = sync_mgr::pull_changes(
                                    &mut guard.store,
                                    &local_dir,
                                    &sync_cfg_snapshot,
                                    pw.as_deref(),
                                ) {
                                    guard.sync_config.last_sync_pull_at = Some(now_unix());
                                    if pulled > 0 {
                                        if let Ok(paths) = guard.store.list_noted_paths() {
                                            guard.noted_cache.clear();
                                            for p in paths {
                                                guard.noted_cache.insert(normalize_path(&p));
                                                guard.noted_cache.insert(p);
                                            }
                                        }
                                        guard.sync_config.push_activity(format!(
                                            "Auto-pulled {pulled} update(s) from cloud"
                                        ));
                                    }
                                }
                            }
                            match sync_mgr::perform_backup(
                                &guard.store,
                                &local_dir,
                                &sync_cfg_snapshot,
                                pw.as_deref(),
                                false,
                            ) {
                                Ok((_, _, notes_saved, size_bytes)) => {
                                    let now = now_unix();
                                    guard.sync_config.last_backup_at = Some(now);
                                    guard.sync_config.local_last_backup_at = Some(now);
                                    if sync_cfg_snapshot.enabled {
                                        guard.sync_config.remote_last_backup_at = Some(now);
                                    }
                                    guard.sync_config.last_error = None;
                                    let target_label = if sync_cfg_snapshot.enabled {
                                        sync_cfg_snapshot.provider.as_str()
                                    } else {
                                        "local mirror"
                                    };
                                    guard.sync_config.push_activity(format!(
                                        "Auto-backup: {notes_saved} note(s) ({}) → {target_label}",
                                        format_bytes(size_bytes)
                                    ));
                                }
                                Err(e) => {
                                    eprintln!("[fn-agent] auto-backup error: {e}");
                                    guard.sync_config.last_error = Some(e.clone());
                                    guard
                                        .sync_config
                                        .push_activity(format!("Auto-backup failed: {e}"));
                                }
                            }
                            save_json_file(
                                &guard.support_dir.join("sync_config.json"),
                                &guard.sync_config,
                            );
                        }
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(21_600));
            }
        });
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let _ = &server_threads;
        run_hover_loop(state);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        for handle in server_threads {
            let _ = handle.join();
        }
    }
}
