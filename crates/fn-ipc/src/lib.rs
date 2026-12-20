//! Length-prefixed IPC protocol shared across `fn-agent`, Tauri UI, `fnote` CLI,
//! macOS Finder Sync extension, and Windows shell DLL.

#[cfg(windows)]
pub mod win_pipe;

use fn_core::{
    CustomWidget, DraftRecord, NoteRecord, PeekConfig, StatsCache, SyncStatusInfo, VersionFamily,
};
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use std::time::Duration;
use thiserror::Error;

pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;
pub const DEFAULT_SHELL_TIMEOUT: Duration = Duration::from_millis(100);
pub const MACOS_APP_GROUP_SOCKET: &str = "group.com.foldernote.shared/foldernote.sock";
pub const WINDOWS_NAMED_PIPE: &str = r"\\.\pipe\foldernote-agent";

#[derive(Debug, Error)]
pub enum IpcError {
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("frame length {0} exceeds max {MAX_FRAME_BYTES}")]
    FrameTooLarge(usize),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ping,
    HasNote {
        paths: Vec<String>,
    },
    GetNote {
        path: String,
        include_private_unlocked: bool,
    },
    SaveNote {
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
    },
    SaveDraft {
        path: String,
        title: String,
        summary: String,
        body_md: String,
    },
    DeleteNote {
        path: String,
    },
    Search {
        query: String,
        limit: usize,
    },
    ListNotes {
        tag: Option<String>,
        status: Option<String>,
        limit: usize,
    },
    ListOrphans,
    ActivitySummary,
    HoverStatus,
    RelinkOrphan {
        folder_uid: String,
        new_path: String,
        new_volume_uuid: String,
    },
    OpenEditor {
        path: String,
        is_background_click: bool,
    },
    ShowPeek {
        path: String,
        cursor_x: i32,
        cursor_y: i32,
    },
    HidePeek,
    SetPaused {
        paused: bool,
    },
    ComputeStats {
        path: String,
    },
    ExportAll {
        format: String,
        include_private: bool,
    },
    DraftAssist {
        path: String,
    },
    ActivateLicense {
        key: String,
    },
    LicenseStatus,
    HandleUrl {
        url: String,
    },
    GetVersionFamily {
        path: String,
    },
    GetPeekConfig,
    SetPeekConfig {
        config: PeekConfig,
    },
    ListWidgets,
    UpsertWidget {
        widget: CustomWidget,
    },
    DeleteWidget {
        id: String,
    },
    GetSyncStatus,
    ConfigureSync {
        enabled: bool,
        provider: String,
        custom_dir: Option<String>,
        passphrase: Option<String>,
    },
    BackupNow {
        include_private: bool,
    },
    SyncNow {
        include_private: bool,
    },
    RestoreLatest {
        passphrase: Option<String>,
    },
    RestoreSnapshot {
        path: String,
        passphrase: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchHit {
    pub folder_uid: String,
    pub path: String,
    pub title: String,
    pub summary: String,
    pub status: Option<String>,
    pub color: Option<String>,
    pub pinned: bool,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong {
        version: String,
        agent_pid: u32,
        paused: bool,
        noted_count: usize,
    },
    NotePresence {
        present: Vec<bool>,
    },
    NoteData {
        note: Option<NoteRecord>,
        draft: Option<DraftRecord>,
        tags: Vec<String>,
        stats: Option<StatsCache>,
    },
    SearchResults {
        hits: Vec<SearchHit>,
    },
    Orphans {
        items: Vec<(String, String)>,
    },
    ActivitySummary {
        total_notes: usize,
        private_notes: usize,
        orphan_folders: usize,
        active_days: Vec<(String, usize)>,
    },
    HoverStatus {
        accessibility_trusted: bool,
    },
    StatsData {
        stats: StatsCache,
    },
    ExportData {
        format: String,
        content: String,
    },
    DraftSuggestion {
        summary: String,
        model_used: String,
    },
    LicenseInfo {
        activated: bool,
        serial: Option<u16>,
        max_licenses: u16,
    },
    VersionFamilyData {
        family: Option<VersionFamily>,
    },
    PeekConfigData {
        config: PeekConfig,
    },
    WidgetsData {
        builtin: Vec<String>,
        custom: Vec<CustomWidget>,
    },
    SyncStatus {
        status: SyncStatusInfo,
    },
    BackupResult {
        path: String,
        snapshot_count: usize,
        notes_saved: usize,
    },
    RestoreResult {
        restored: usize,
        source: String,
    },
    Ack,
    Error {
        message: String,
    },
}

pub fn write_frame<W: Write, T: Serialize>(writer: &mut W, msg: &T) -> Result<(), IpcError> {
    let payload = serde_json::to_vec(msg)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    let len = payload.len() as u32;
    writer.write_all(&len.to_le_bytes())?;
    writer.write_all(&payload)?;
    writer.flush()?;
    Ok(())
}

pub fn read_frame<R: Read, T: for<'de> Deserialize<'de>>(reader: &mut R) -> Result<T, IpcError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    let msg = serde_json::from_slice(&payload)?;
    Ok(msg)
}

/// Send a single length-prefixed request over the platform IPC endpoint.
#[cfg(unix)]
pub fn send_request(endpoint: &str, req: &Request, timeout: Duration) -> Result<Response, IpcError> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(endpoint)?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    write_frame(&mut stream, req)?;
    read_frame(&mut stream)
}

/// Send a single length-prefixed request over the Windows Named Pipe.
#[cfg(windows)]
pub fn send_request(endpoint: &str, req: &Request, timeout: Duration) -> Result<Response, IpcError> {
    let mut stream = win_pipe::NamedPipeStream::connect(endpoint, timeout)?;
    write_frame(&mut stream, req)?;
    read_frame(&mut stream)
}
