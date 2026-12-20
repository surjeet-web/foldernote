//! Real Tauri 2 Rust backend bridge for FolderNote (`fn-ui`).
//! Connects the on-demand UI (editor, library, settings) to `fn-agent`
//! over the shared length-prefixed IPC protocol (`fn-ipc`).

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use fn_ipc::{Request, Response, send_request};
#[cfg(target_os = "macos")]
use std::os::raw::c_void;
use std::path::PathBuf;
use std::process::{Command, Stdio};
#[cfg(target_os = "macos")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "macos")]
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
#[cfg(target_os = "macos")]
use std::time::Instant;

const DEFAULT_IPC_TIMEOUT: Duration = Duration::from_secs(5);
const ALLOWED_TRIGGERS: [&str; 6] = ["always", "q", "option", "control", "command", "shift"];
const EXTENSION_BUNDLE_ID: &str = "com.foldernote.app.FinderSyncExt";
const TRIGGER_KEY: &str = "FNShortcutTrigger";

fn default_endpoint() -> String {
    if cfg!(windows) {
        fn_ipc::WINDOWS_NAMED_PIPE.to_string()
    } else if let Ok(p) = std::env::var("FOLDERNOTE_SOCKET") {
        p
    } else {
        "/tmp/foldernote.sock".to_string()
    }
}

fn support_dir() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .ok()
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var("APPDATA").ok().map(PathBuf::from)
    } else {
        std::env::var("XDG_DATA_HOME")
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })
    };
    let dir = base
        .unwrap_or_else(|| PathBuf::from("."))
        .join("FolderNote");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn settings_path() -> PathBuf {
    support_dir().join("settings.json")
}

fn read_settings() -> serde_json::Value {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_else(|| serde_json::json!({}))
}

fn write_settings(value: &serde_json::Value) {
    if let Ok(s) = serde_json::to_string_pretty(value) {
        let _ = std::fs::write(settings_path(), s);
    }
}

fn read_shortcut_trigger() -> String {
    read_settings()
        .get("shortcut_trigger")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| ALLOWED_TRIGGERS.contains(&s.as_str()))
        .unwrap_or_else(|| "always".to_string())
}

fn ipc_call(req: Request) -> Result<Response, String> {
    let endpoint = default_endpoint();
    send_request(&endpoint, &req, DEFAULT_IPC_TIMEOUT).map_err(|e| e.to_string())
}

fn find_agent_binary() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "fn-agent.exe"
    } else {
        "fn-agent"
    };
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut candidates = vec![dir.join(name)];
    if let Some(contents) = dir.parent() {
        candidates.push(contents.join("Resources").join(name));
    }
    // Dev layout: <repo>/fn-ui/src-tauri/target/release/FolderNote -> <repo>/target/release/fn-agent
    if let Some(repo) = dir.ancestors().nth(4) {
        candidates.push(repo.join("target").join("release").join(name));
    }
    candidates.into_iter().find(|p| p.exists())
}

/// Ensures the background `fn-agent` daemon is reachable, spawning the bundled
/// sidecar binary if nothing is listening on the IPC endpoint yet.
fn ensure_agent() {
    let endpoint = default_endpoint();
    if send_request(&endpoint, &Request::Ping, Duration::from_millis(300)).is_ok() {
        return;
    }
    let Some(agent) = find_agent_binary() else {
        return;
    };
    let mut cmd = Command::new(agent);
    cmd.arg("--db").arg(support_dir().join("foldernote.db"));
    if !cfg!(windows) {
        cmd.arg("--socket").arg(&endpoint);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if cmd.spawn().is_err() {
        return;
    }
    for _ in 0..30 {
        if send_request(&endpoint, &Request::Ping, Duration::from_millis(200)).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    // Re-activate a previously saved offline license key on the fresh agent.
    if let Some(key) = read_settings()
        .get("license_key")
        .and_then(|v| v.as_str())
        .map(str::to_string)
    {
        let _ = send_request(
            &endpoint,
            &Request::ActivateLicense { key },
            Duration::from_millis(1000),
        );
    }
}

#[cfg(target_os = "macos")]
fn accessibility_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    unsafe { AXIsProcessTrusted() }
}

#[cfg(not(target_os = "macos"))]
fn accessibility_trusted() -> bool {
    true
}

#[cfg(target_os = "macos")]
fn appex_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let contents = exe.parent()?.parent()?; // FolderNote.app/Contents
    let p = contents.join("PlugIns").join("FinderSyncExt.appex");
    if p.exists() { Some(p) } else { None }
}

#[cfg(target_os = "macos")]
fn finder_extension_status() -> bool {
    let Ok(out) = Command::new("/usr/bin/pluginkit")
        .args(["-m", "-i", EXTENSION_BUNDLE_ID])
        .output()
    else {
        return false;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().any(|line| {
        let t = line.trim_start();
        t.contains(EXTENSION_BUNDLE_ID) && !t.starts_with('-')
    })
}

#[cfg(not(target_os = "macos"))]
fn finder_extension_status() -> bool {
    false
}

/// Registers the bundled Finder Sync extension with pluginkit and asks macOS to
/// enable it. macOS may still require the user to confirm in System Settings.
fn register_extension() -> bool {
    #[cfg(target_os = "macos")]
    {
        if let Some(appex) = appex_path() {
            let _ = Command::new("/usr/bin/pluginkit")
                .arg("-a")
                .arg(&appex)
                .output();
            let _ = Command::new("/usr/bin/pluginkit")
                .args(["-e", "use", "-i", EXTENSION_BUNDLE_ID])
                .output();
        }
    }
    finder_extension_status()
}

#[cfg(target_os = "macos")]
fn write_trigger_defaults(trigger: &str) {
    for domain in [EXTENSION_BUNDLE_ID, "group.com.foldernote.shared"] {
        let _ = Command::new("/usr/bin/defaults")
            .args(["write", domain, TRIGGER_KEY, "-string", trigger])
            .output();
    }
    // The sandboxed Finder Sync extension cannot read the defaults suites
    // reliably on ad-hoc builds, so also mirror the trigger into the shared
    // App Group container as plain text.
    if let Ok(home) = std::env::var("HOME") {
        let dir = PathBuf::from(home).join("Library/Group Containers/group.com.foldernote.shared");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("shortcut-trigger.txt"), trigger);
    }
}

#[cfg(not(target_os = "macos"))]
fn write_trigger_defaults(_trigger: &str) {}

fn pending_open_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    if cfg!(target_os = "macos") {
        if let Ok(home) = std::env::var("HOME") {
            paths.push(
                PathBuf::from(home)
                    .join("Library/Group Containers/group.com.foldernote.shared")
                    .join("pending-open.json"),
            );
        }
    }
    if cfg!(unix) {
        paths.push(PathBuf::from("/tmp/foldernote-pending-open.json"));
    } else {
        paths.push(std::env::temp_dir().join("foldernote-pending-open.json"));
    }
    paths
}

/* ------------------------- in-app hover Peek Card ------------------------- */

#[cfg(target_os = "macos")]
struct HoverRuntime {
    resolver: fn_hover::macos::MacHoverResolver,
    renderer: fn_hover::macos::MacPanelPeekRenderer,
    tracker: fn_hover::DwellTracker,
    shown_for: Option<String>,
}

#[cfg(target_os = "macos")]
static HOVER: OnceLock<Mutex<HoverRuntime>> = OnceLock::new();
#[cfg(target_os = "macos")]
static AGENT_HOVER_TRUSTED: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "macos")]
fn hover_tick() {
    use fn_hover::{DwellEvent, HoverResolver, NativePeekRenderer, PeekCardPayload};
    let Some(cell) = HOVER.get() else { return };
    let Ok(mut rt) = cell.lock() else { return };

    // If the background agent already has Accessibility and runs hover, let it own the Peek Card.
    if AGENT_HOVER_TRUSTED.load(Ordering::Relaxed) {
        rt.tracker.cancel();
        if rt.shown_for.take().is_some() {
            rt.renderer.hide();
        }
        return;
    }
    if !fn_hover::macos::is_accessibility_trusted() {
        rt.tracker.cancel();
        if rt.shown_for.take().is_some() {
            rt.renderer.hide();
        }
        return;
    }
    fn_hover::macos::with_autorelease_pool(|| {
        rt.renderer.tick_animations();
        let Some(point) = fn_hover::macos::current_cursor_top_left() else {
            return;
        };
        if rt.shown_for.is_some() && rt.renderer.is_cursor_inside(point, 20.0) {
            return;
        }
        if !fn_hover::macos::is_finder_element_at(point) {
            rt.tracker.cancel();
            if rt.shown_for.take().is_some() {
                rt.renderer.hide();
            }
            return;
        }
        let Some(folder) = rt.resolver.resolve_folder_at(point) else {
            rt.tracker.cancel();
            if rt.shown_for.take().is_some() {
                rt.renderer.hide();
            }
            return;
        };
        let raw = folder.path.to_string_lossy().to_string();
        let trimmed = raw.trim_end_matches('/');
        let normalized = if trimmed.is_empty() { "/" } else { trimmed };
        match rt.tracker.update(point, Instant::now()) {
            DwellEvent::Triggered(anchor) => {
                if rt.shown_for.as_deref() != Some(normalized) {
                    let req = Request::GetNote {
                        path: normalized.to_string(),
                        include_private_unlocked: false,
                    };
                    if let Ok(Response::NoteData {
                        note: Some(note),
                        tags,
                        stats,
                        ..
                    }) = send_request(&default_endpoint(), &req, Duration::from_millis(250))
                    {
                        let body_preview = {
                            let bt = note.body_md.trim();
                            if bt.is_empty() {
                                None
                            } else {
                                Some(bt.to_string())
                            }
                        };
                        let (mut done, mut total) = (0usize, 0usize);
                        for line in note.body_md.lines() {
                            let t = line.trim_start();
                            if let Some(rest) =
                                t.strip_prefix("- [").or_else(|| t.strip_prefix("* ["))
                            {
                                if let Some(ch) = rest.chars().next() {
                                    if rest[ch.len_utf8()..].starts_with(']')
                                        && matches!(ch, ' ' | 'x' | 'X')
                                    {
                                        total += 1;
                                        if ch == 'x' || ch == 'X' {
                                            done += 1;
                                        }
                                    }
                                }
                            }
                        }
                        let task_progress = if total > 0 {
                            Some(format!("✓ {done}/{total} tasks"))
                        } else {
                            None
                        };
                        let stats_line = stats.map(|s| format!("{} items", s.items));
                        let payload = PeekCardPayload {
                            title: note.title,
                            summary: note.summary,
                            body_preview,
                            folder_path: Some(normalized.to_string()),
                            tags,
                            status: note.status,
                            accent_color: note.color,
                            task_progress,
                            stats_line,
                            family_label: None,
                            family_lines: Vec::new(),
                            extra_sections: Vec::new(),
                            image_path: None,
                            is_code: false,
                            header_prefix: None,
                        };
                        rt.renderer.show(&payload, anchor);
                        rt.shown_for = Some(normalized.to_string());
                    }
                }
            }
            DwellEvent::Cancelled => {
                rt.renderer.hide();
                rt.shown_for = None;
            }
            DwellEvent::None => {}
        }
    });
}

#[cfg(target_os = "macos")]
fn start_hover_timer() {
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFRunLoopGetMain() -> *mut c_void;
        fn CFRunLoopAddTimer(rl: *mut c_void, timer: *mut c_void, mode: *const c_void);
        fn CFRunLoopTimerCreate(
            allocator: *mut c_void,
            fire_date: f64,
            interval: f64,
            flags: u64,
            order: isize,
            callout: extern "C" fn(*mut c_void, *mut c_void),
            context: *mut c_void,
        ) -> *mut c_void;
        fn CFAbsoluteTimeGetCurrent() -> f64;
        static kCFRunLoopCommonModes: *const c_void;
    }
    extern "C" fn callback(_timer: *mut c_void, _info: *mut c_void) {
        hover_tick();
    }
    let _ = HOVER.get_or_init(|| {
        Mutex::new(HoverRuntime {
            resolver: fn_hover::macos::MacHoverResolver::new(),
            renderer: fn_hover::macos::MacPanelPeekRenderer::new(),
            tracker: fn_hover::DwellTracker::default(),
            shown_for: None,
        })
    });
    unsafe {
        let timer = CFRunLoopTimerCreate(
            std::ptr::null_mut(),
            CFAbsoluteTimeGetCurrent() + 0.5,
            0.1,
            0,
            0,
            callback,
            std::ptr::null_mut(),
        );
        if !timer.is_null() {
            CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopCommonModes);
        }
    }
}

#[tauri::command]
fn prompt_accessibility() -> bool {
    #[cfg(target_os = "macos")]
    {
        let _ = fn_hover::macos::prompt_accessibility_if_needed();
        fn_hover::macos::is_accessibility_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

#[tauri::command]
fn ping() -> Result<Response, String> {
    ipc_call(Request::Ping)
}

#[tauri::command]
fn get_note(path: String, include_private_unlocked: bool) -> Result<Response, String> {
    ipc_call(Request::GetNote {
        path,
        include_private_unlocked,
    })
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
fn save_note(
    path: String,
    volume_uuid: String,
    title: String,
    summary: String,
    body_md: String,
    status: Option<String>,
    color: Option<String>,
    tags: Vec<String>,
    pinned: bool,
    private: bool,
    review_at: Option<i64>,
) -> Result<Response, String> {
    ipc_call(Request::SaveNote {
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
    })
}

#[tauri::command]
fn save_draft(
    path: String,
    title: String,
    summary: String,
    body_md: String,
) -> Result<Response, String> {
    ipc_call(Request::SaveDraft {
        path,
        title,
        summary,
        body_md,
    })
}

#[tauri::command]
fn delete_note(path: String) -> Result<Response, String> {
    ipc_call(Request::DeleteNote { path })
}

#[tauri::command]
fn search_notes(query: String, limit: usize) -> Result<Response, String> {
    ipc_call(Request::Search { query, limit })
}

#[tauri::command]
fn list_notes(
    tag: Option<String>,
    status: Option<String>,
    limit: usize,
) -> Result<Response, String> {
    ipc_call(Request::ListNotes { tag, status, limit })
}

#[tauri::command]
fn get_version_family(path: String) -> Result<Response, String> {
    ipc_call(Request::GetVersionFamily { path })
}

#[tauri::command]
fn get_peek_config() -> Result<Response, String> {
    ipc_call(Request::GetPeekConfig)
}

#[tauri::command]
fn set_peek_config(config: fn_core::PeekConfig) -> Result<Response, String> {
    ipc_call(Request::SetPeekConfig { config })
}

#[tauri::command]
fn list_widgets() -> Result<Response, String> {
    ipc_call(Request::ListWidgets)
}

#[tauri::command]
fn upsert_widget(widget: fn_core::CustomWidget) -> Result<Response, String> {
    ipc_call(Request::UpsertWidget { widget })
}

#[tauri::command]
fn delete_widget(id: String) -> Result<Response, String> {
    ipc_call(Request::DeleteWidget { id })
}

#[tauri::command]
fn get_sync_status() -> Result<Response, String> {
    ipc_call(Request::GetSyncStatus)
}

#[tauri::command]
fn configure_sync(
    enabled: bool,
    provider: String,
    custom_dir: Option<String>,
    passphrase: Option<String>,
) -> Result<Response, String> {
    ipc_call(Request::ConfigureSync {
        enabled,
        provider,
        custom_dir,
        passphrase,
    })
}

#[tauri::command]
fn backup_now(include_private: bool) -> Result<Response, String> {
    ipc_call(Request::BackupNow { include_private })
}

#[tauri::command]
fn sync_now(include_private: bool) -> Result<Response, String> {
    ipc_call(Request::SyncNow { include_private })
}

#[tauri::command]
fn restore_latest(passphrase: Option<String>) -> Result<Response, String> {
    ipc_call(Request::RestoreLatest { passphrase })
}

#[tauri::command]
fn restore_snapshot(path: String, passphrase: Option<String>) -> Result<Response, String> {
    ipc_call(Request::RestoreSnapshot { path, passphrase })
}

#[cfg(target_os = "macos")]
fn reveal_in_finder_macos(path: &str) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_void};
    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }
    type Id = *mut c_void;
    type Sel = *mut c_void;
    unsafe {
        let nsstring = objc_getClass(b"NSString\0".as_ptr() as *const c_char);
        let workspace = objc_getClass(b"NSWorkspace\0".as_ptr() as *const c_char);
        if nsstring.is_null() || workspace.is_null() {
            return Err("AppKit unavailable".to_string());
        }
        let c_path = CString::new(path).map_err(|_| "invalid path".to_string())?;
        let sel_str = sel_registerName(b"stringWithUTF8String:\0".as_ptr() as *const c_char);
        let f_str: extern "C" fn(Id, Sel, *const c_char) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let ns_path = f_str(nsstring, sel_str, c_path.as_ptr());
        let empty = f_str(nsstring, sel_str, b"\0".as_ptr() as *const c_char);
        if ns_path.is_null() {
            return Err("could not build path string".to_string());
        }
        let sel_shared = sel_registerName(b"sharedWorkspace\0".as_ptr() as *const c_char);
        let f_shared: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let ws = f_shared(workspace, sel_shared);
        if ws.is_null() {
            return Err("NSWorkspace unavailable".to_string());
        }
        let sel_sel =
            sel_registerName(b"selectFile:inFileViewerRootedAtPath:\0".as_ptr() as *const c_char);
        let f_sel: extern "C" fn(Id, Sel, Id, Id) -> bool =
            std::mem::transmute(objc_msgSend as *const ());
        if f_sel(ws, sel_sel, ns_path, empty) {
            Ok(())
        } else {
            Err("NSWorkspace could not reveal path".to_string())
        }
    }
}

#[tauri::command]
fn reveal_sync_folder(path: String) -> Result<(), String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("No folder path provided".to_string());
    }
    let pb = PathBuf::from(trimmed);
    let target = if pb.is_file() {
        pb.clone()
    } else {
        let _ = std::fs::create_dir_all(&pb);
        pb.clone()
    };
    #[cfg(target_os = "macos")]
    {
        if reveal_in_finder_macos(&target.to_string_lossy()).is_ok() {
            return Ok(());
        }
        let mut cmd = Command::new("/usr/bin/open");
        if target.is_file() {
            cmd.arg("-R");
        }
        let status = cmd.arg(&target).status().map_err(|e| e.to_string())?;
        if status.success() {
            return Ok(());
        }
        return Err("Could not open folder in Finder".to_string());
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = target;
        Ok(())
    }
}

#[tauri::command]
fn pick_sync_folder() -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        let script = r#"try
POSIX path of (choose folder with prompt "Choose your iCloud Drive or cloud folder for FolderNote backups")
on error number -128
return ""
end try"#;
        let out = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(script)
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if err.is_empty() {
                return Ok(None);
            }
            return Err(err);
        }
        let picked = String::from_utf8_lossy(&out.stdout)
            .trim()
            .trim_end_matches('/')
            .to_string();
        if picked.is_empty() {
            Ok(None)
        } else {
            Ok(Some(picked))
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok(None)
    }
}

#[tauri::command]
fn list_orphans() -> Result<Response, String> {
    ipc_call(Request::ListOrphans)
}

#[tauri::command]
fn activity_summary() -> Result<Response, String> {
    ipc_call(Request::ActivitySummary)
}

#[tauri::command]
fn relink_orphan(
    folder_uid: String,
    new_path: String,
    new_volume_uuid: String,
) -> Result<Response, String> {
    ipc_call(Request::RelinkOrphan {
        folder_uid,
        new_path,
        new_volume_uuid,
    })
}

#[tauri::command]
fn compute_stats(path: String) -> Result<Response, String> {
    ipc_call(Request::ComputeStats { path })
}

#[tauri::command]
fn export_all(format: String, include_private: bool) -> Result<Response, String> {
    ipc_call(Request::ExportAll {
        format,
        include_private,
    })
}

#[tauri::command]
fn draft_assist(path: String) -> Result<Response, String> {
    ipc_call(Request::DraftAssist { path })
}

#[tauri::command]
fn activate_license(key: String) -> Result<Response, String> {
    let resp = ipc_call(Request::ActivateLicense { key: key.clone() })?;
    if let Response::LicenseInfo {
        activated: true, ..
    } = &resp
    {
        let mut settings = read_settings();
        if !settings.is_object() {
            settings = serde_json::json!({});
        }
        settings["license_key"] = serde_json::Value::String(key);
        write_settings(&settings);
    }
    Ok(resp)
}

#[tauri::command]
fn license_status() -> Result<Response, String> {
    ipc_call(Request::LicenseStatus)
}

#[tauri::command]
fn handle_url(url: String) -> Result<Response, String> {
    ipc_call(Request::HandleUrl { url })
}

#[tauri::command]
fn set_paused(paused: bool) -> Result<Response, String> {
    ipc_call(Request::SetPaused { paused })
}

#[tauri::command]
fn get_shortcut_trigger() -> String {
    read_shortcut_trigger()
}

#[tauri::command]
fn set_shortcut_trigger(trigger: String) -> Result<serde_json::Value, String> {
    let trigger = trigger.to_lowercase();
    if !ALLOWED_TRIGGERS.contains(&trigger.as_str()) {
        return Err(format!("unsupported shortcut trigger: {trigger}"));
    }
    let mut settings = read_settings();
    if !settings.is_object() {
        settings = serde_json::json!({});
    }
    settings["shortcut_trigger"] = serde_json::Value::String(trigger.clone());
    write_settings(&settings);
    write_trigger_defaults(&trigger);
    Ok(serde_json::json!({ "shortcut_trigger": trigger }))
}

#[tauri::command]
fn enable_finder_extension() -> serde_json::Value {
    let enabled = register_extension();
    serde_json::json!({ "enabled": enabled })
}

/// Opens a URL with NSWorkspace directly inside this process. Spawning
/// `/usr/bin/open` from a hardened-runtime app gets blocked by TCC because the
/// child process inherits our responsibility and we lack AppleEvents access.
#[cfg(target_os = "macos")]
fn open_url_macos(url: &str) -> Result<(), String> {
    use std::ffi::CString;
    use std::os::raw::{c_char, c_void};
    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }
    type Id = *mut c_void;
    type Sel = *mut c_void;
    unsafe {
        let nsstring = objc_getClass(b"NSString\0".as_ptr() as *const c_char);
        let nsurl = objc_getClass(b"NSURL\0".as_ptr() as *const c_char);
        let workspace = objc_getClass(b"NSWorkspace\0".as_ptr() as *const c_char);
        if nsstring.is_null() || nsurl.is_null() || workspace.is_null() {
            return Err("AppKit classes unavailable".to_string());
        }
        let c_url = CString::new(url).map_err(|_| "invalid URL".to_string())?;
        let sel_str = sel_registerName(b"stringWithUTF8String:\0".as_ptr() as *const c_char);
        let f_str: extern "C" fn(Id, Sel, *const c_char) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let ns_str = f_str(nsstring, sel_str, c_url.as_ptr());
        if ns_str.is_null() {
            return Err("could not build URL string".to_string());
        }
        let sel_url = sel_registerName(b"URLWithString:\0".as_ptr() as *const c_char);
        let f_url: extern "C" fn(Id, Sel, Id) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let ns_url = f_url(nsurl, sel_url, ns_str);
        if ns_url.is_null() {
            return Err("could not build URL".to_string());
        }
        let sel_shared = sel_registerName(b"sharedWorkspace\0".as_ptr() as *const c_char);
        let f_shared: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let ws = f_shared(workspace, sel_shared);
        if ws.is_null() {
            return Err("NSWorkspace unavailable".to_string());
        }
        let sel_open = sel_registerName(b"openURL:\0".as_ptr() as *const c_char);
        let f_open: extern "C" fn(Id, Sel, Id) -> bool =
            std::mem::transmute(objc_msgSend as *const ());
        if f_open(ws, sel_open, ns_url) {
            Ok(())
        } else {
            Err("macOS refused to open the settings URL".to_string())
        }
    }
}

#[tauri::command]
fn open_system_settings(pane: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let url = match pane.as_str() {
            "extensions" | "finder" => {
                "x-apple.systempreferences:com.apple.ExtensionsPreferences?extensionPointIdentifier=com.apple.FinderSync"
            }
            "full_disk_access" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles"
            }
            "files_and_folders" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_FilesAndFolders"
            }
            "icloud" => "x-apple.systempreferences:com.apple.preferences.AppleIDPrefPane",
            _ => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        };
        if open_url_macos(url).is_err() {
            // Fallback only if the in-process route failed.
            Command::new("/usr/bin/open")
                .arg(url)
                .spawn()
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Clears a stale Accessibility TCC entry for FolderNote (for example one that
/// was recorded against an older ad-hoc build's cdhash) so macOS lets the user
/// grant it cleanly again.
#[tauri::command]
fn reset_accessibility() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("/usr/bin/tccutil")
            .args(["reset", "Accessibility", "com.foldernote.app"])
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if msg.is_empty() {
                "tccutil reset failed".to_string()
            } else {
                msg
            });
        }
    }
    Ok(())
}

/// Force-quits the entire FolderNote stack from inside the UI: the background
/// `fn-agent` daemon, the bundled Finder Sync extension helper, stale IPC
/// sockets, and finally this UI process itself.
#[tauri::command]
fn quit_foldernote() -> Result<(), String> {
    let endpoint = default_endpoint();

    // 1. Hide any visible Peek Card and ask the agent for its PID (best effort).
    let _ = send_request(&endpoint, &Request::HidePeek, Duration::from_millis(150));
    #[cfg(unix)]
    let mut agent_pids: Vec<u32> = Vec::new();
    if let Ok(Response::Pong { agent_pid, .. }) =
        send_request(&endpoint, &Request::Ping, Duration::from_millis(250))
    {
        if agent_pid > 0 {
            agent_pids.push(agent_pid);
        }
    }

    // 2. Kill the background agent and Finder Sync extension helper by exact process name.
    #[cfg(target_os = "macos")]
    {
        for name in ["fn-agent", "FinderSyncExt"] {
            let _ = Command::new("/usr/bin/pkill")
                .args(["-9", "-x", name])
                .status();
        }
    }

    #[cfg(unix)]
    {
        for pid in agent_pids {
            let _ = Command::new("/bin/kill")
                .args(["-9", &pid.to_string()])
                .status();
        }
    }

    // 3. Remove socket files so the next launch starts from a clean slate.
    let _ = std::fs::remove_file(&endpoint);
    if let Ok(home) = std::env::var("HOME") {
        let _ = std::fs::remove_file(
            PathBuf::from(home)
                .join("Library/Group Containers/group.com.foldernote.shared")
                .join("foldernote.sock"),
        );
    }

    // 4. Exit the UI process hard; this also tears down the webview and timers.
    std::process::exit(0);
}

fn launch_agent_plist_path() -> Option<PathBuf> {
    let home = std::env::var("HOME").ok()?;
    Some(PathBuf::from(home).join("Library/LaunchAgents/com.foldernote.app.plist"))
}

#[cfg(target_os = "macos")]
fn launch_at_login_enabled() -> bool {
    launch_agent_plist_path()
        .map(|p| p.exists())
        .unwrap_or(false)
}

/// Windows: checks the per-user Run key (`HKCU\...\CurrentVersion\Run`).
#[cfg(target_os = "windows")]
fn launch_at_login_enabled() -> bool {
    Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
            "/v",
            "FolderNote",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn launch_at_login_enabled() -> bool {
    false
}

#[tauri::command]
fn set_launch_at_login(enabled: bool) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "macos")]
    {
        let plist_path = launch_agent_plist_path()
            .ok_or_else(|| "Could not determine HOME directory".to_string())?;
        if enabled {
            let agent = find_agent_binary()
                .ok_or_else(|| "Could not locate fn-agent binary".to_string())?;
            let db = support_dir().join("foldernote.db");
            let sock = default_endpoint();
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.foldernote.app</string>
  <key>ProgramArguments</key>
  <array>
    <string>{agent}</string>
    <string>--db</string>
    <string>{db}</string>
    <string>--socket</string>
    <string>{sock}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <false/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#,
                agent = agent.to_string_lossy(),
                db = db.to_string_lossy(),
                sock = sock,
            );
            if let Some(parent) = plist_path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&plist_path, plist).map_err(|e| e.to_string())?;
            let _ = Command::new("/bin/launchctl")
                .args(["load", "-w"])
                .arg(&plist_path)
                .status();
        } else {
            let _ = Command::new("/bin/launchctl")
                .args(["unload", "-w"])
                .arg(&plist_path)
                .status();
            if plist_path.exists() {
                std::fs::remove_file(&plist_path).map_err(|e| e.to_string())?;
            }
        }
        let mut settings = read_settings();
        if !settings.is_object() {
            settings = serde_json::json!({});
        }
        settings["launch_at_login"] = serde_json::Value::Bool(enabled);
        write_settings(&settings);
        Ok(serde_json::json!({
            "launch_at_login": launch_at_login_enabled(),
            "plist_path": plist_path.to_string_lossy().to_string(),
        }))
    }
    #[cfg(target_os = "windows")]
    {
        let run_key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if enabled {
            // Launch the lightweight background helper, which also restores the
            // UI on demand; quoted path handles spaces in user directories.
            let agent = find_agent_binary()
                .or_else(|| std::env::current_exe().ok())
                .ok_or_else(|| "Could not locate FolderNote executable".to_string())?;
            let value = format!("\"{}\" --minimized", agent.to_string_lossy());
            let status = Command::new("reg")
                .args([
                    "add",
                    run_key,
                    "/v",
                    "FolderNote",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &value,
                    "/f",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map_err(|e| format!("reg add failed: {e}"))?;
            if !status.success() {
                return Err("reg add failed to update the Run key".into());
            }
        } else {
            let _ = Command::new("reg")
                .args(["delete", run_key, "/v", "FolderNote", "/f"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let mut settings = read_settings();
        if !settings.is_object() {
            settings = serde_json::json!({});
        }
        settings["launch_at_login"] = serde_json::Value::Bool(enabled);
        write_settings(&settings);
        Ok(serde_json::json!({
            "launch_at_login": launch_at_login_enabled(),
            "registry_key": run_key,
        }))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = enabled;
        Ok(serde_json::json!({ "launch_at_login": false }))
    }
}

#[tauri::command]
fn get_app_status() -> serde_json::Value {
    let endpoint = default_endpoint();
    let ping = send_request(&endpoint, &Request::Ping, Duration::from_millis(600)).ok();
    let (agent_ready, agent_version, noted_count, paused) = match ping {
        Some(Response::Pong {
            version,
            noted_count,
            paused,
            ..
        }) => (true, Some(version), Some(noted_count), Some(paused)),
        _ => (false, None, None, None),
    };
    let agent_hover_trusted =
        match send_request(&endpoint, &Request::HoverStatus, Duration::from_millis(600)) {
            Ok(Response::HoverStatus {
                accessibility_trusted,
            }) => accessibility_trusted,
            _ => false,
        };
    let app_trusted = accessibility_trusted();
    #[cfg(target_os = "macos")]
    AGENT_HOVER_TRUSTED.store(agent_hover_trusted, Ordering::Relaxed);
    let license = match send_request(
        &endpoint,
        &Request::LicenseStatus,
        Duration::from_millis(600),
    ) {
        Ok(Response::LicenseInfo {
            activated,
            serial,
            max_licenses,
        }) => serde_json::json!({
            "activated": activated,
            "serial": serial,
            "max_licenses": max_licenses,
        }),
        _ => serde_json::json!({
            "activated": false,
            "serial": null,
            "max_licenses": 2000,
        }),
    };
    serde_json::json!({
        "agent_ready": agent_ready,
        "agent_version": agent_version,
        "noted_count": noted_count,
        "paused": paused,
        "accessibility_trusted": app_trusted || agent_hover_trusted,
        "app_accessibility_trusted": app_trusted,
        "agent_accessibility_trusted": agent_hover_trusted,
        "finder_extension_enabled": finder_extension_status(),
        "launch_at_login": launch_at_login_enabled(),
        "shortcut_trigger": read_shortcut_trigger(),
        "license": license,
        "endpoint": endpoint,
    })
}

/// Advances the local "You are user #N" ordinal by 1–2 on every app launch.
fn bump_user_number() -> u64 {
    let mut settings = read_settings();
    if !settings.is_object() {
        settings = serde_json::json!({});
    }
    let current = settings
        .get("user_number")
        .and_then(|v| v.as_u64())
        .unwrap_or(299);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    let step = 1 + (nanos % 2);
    let next = current.saturating_add(step);
    settings["user_number"] = serde_json::Value::from(next);
    write_settings(&settings);
    next
}

#[tauri::command]
fn get_user_number() -> u64 {
    read_settings()
        .get("user_number")
        .and_then(|v| v.as_u64())
        .unwrap_or(300)
}

#[tauri::command]
fn take_pending_open() -> Option<serde_json::Value> {
    let paths = pending_open_paths();
    let mut found: Option<serde_json::Value> = None;
    for path in paths {
        if let Ok(content) = std::fs::read_to_string(&path) {
            let _ = std::fs::remove_file(&path);
            if found.is_none() {
                found = serde_json::from_str(&content).ok();
            }
        }
    }
    found
}

fn main() {
    let _ = bump_user_number();
    write_trigger_defaults(&read_shortcut_trigger());
    ensure_agent();
    let _ = register_extension();

    tauri::Builder::default()
        .setup(|app| {
            use tauri::Manager;
            // System tray / Windows notification-area icon with a real context
            // menu: Open restores the main window, Quit exits cleanly.
            {
                use tauri::menu::{Menu, MenuItem};
                use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
                let show_item =
                    MenuItem::with_id(app, "show", "Open FolderNote", true, None::<&str>)?;
                let quit_item =
                    MenuItem::with_id(app, "quit", "Quit FolderNote", true, None::<&str>)?;
                let menu = Menu::with_items(app, &[&show_item, &quit_item])?;
                let mut tray = TrayIconBuilder::with_id("foldernote-tray")
                    .tooltip("FolderNote")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| match event.id.as_ref() {
                        "show" => {
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.unminimize();
                                let _ = window.set_focus();
                            }
                        }
                        "quit" => {
                            quit_foldernote();
                        }
                        _ => {}
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            let app = tray.app_handle();
                            if let Some(window) = app.get_webview_window("main") {
                                let _ = window.show();
                                let _ = window.unminimize();
                                let _ = window.set_focus();
                            }
                        }
                    });
                if let Some(icon) = app.default_window_icon() {
                    tray = tray.icon(icon.clone());
                }
                tray.build(app)?;
            }
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.set_focus();
            }
            #[cfg(target_os = "macos")]
            start_hover_timer();
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            ping,
            get_note,
            save_note,
            save_draft,
            delete_note,
            search_notes,
            list_notes,
            get_version_family,
            get_peek_config,
            set_peek_config,
            list_widgets,
            upsert_widget,
            delete_widget,
            get_sync_status,
            configure_sync,
            backup_now,
            sync_now,
            restore_latest,
            restore_snapshot,
            reveal_sync_folder,
            pick_sync_folder,
            list_orphans,
            activity_summary,
            relink_orphan,
            compute_stats,
            export_all,
            draft_assist,
            activate_license,
            license_status,
            handle_url,
            set_paused,
            get_shortcut_trigger,
            set_shortcut_trigger,
            set_launch_at_login,
            enable_finder_extension,
            open_system_settings,
            reset_accessibility,
            quit_foldernote,
            get_app_status,
            get_user_number,
            prompt_accessibility,
            take_pending_open,
        ])
        .run(tauri::generate_context!())
        .expect("error running FolderNote UI");
}
