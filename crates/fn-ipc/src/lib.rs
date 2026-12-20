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
/// Wire protocol version. v1 was the bare `Request`/`Response` frames shipped
/// with FolderNote 1.0; v2 wraps them in an envelope carrying the protocol
/// version and a per-connection request id. Servers accept both so a 1.0 CLI
/// keeps working during an in-place upgrade.
pub const PROTOCOL_VERSION: u16 = 2;
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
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
    #[error("timed out waiting for agent")]
    Timeout,
    #[error("protocol version {0} is newer than supported {PROTOCOL_VERSION}")]
    UnsupportedProtocol(u16),
    #[error("agent error [{code}]: {message}")]
    Agent { code: String, message: String },
}

impl IpcError {
    /// Stable machine-readable error code for structured responses.
    pub fn code(&self) -> &'static str {
        match self {
            IpcError::Io(_) => "io",
            IpcError::Serde(_) => "bad_request",
            IpcError::FrameTooLarge(_) => "frame_too_large",
            IpcError::Timeout => "timeout",
            IpcError::UnsupportedProtocol(_) => "unsupported_protocol",
            IpcError::Agent { .. } => "agent",
        }
    }

    /// Converts any transport/protocol error into the structured payload sent
    /// to the peer.
    pub fn to_payload(&self) -> IpcErrorPayload {
        let retryable = matches!(self, IpcError::Timeout | IpcError::Io(_));
        IpcErrorPayload {
            code: self.code().to_string(),
            message: self.to_string(),
            retryable,
        }
    }
}

/// Structured error returned by the agent inside a response envelope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IpcErrorPayload {
    pub code: String,
    pub message: String,
    /// True when retrying the same request may succeed (timeouts, busy DB).
    pub retryable: bool,
}

impl IpcErrorPayload {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            message: message.into(),
            retryable: false,
        }
    }

    pub fn retryable(mut self) -> Self {
        self.retryable = true;
        self
    }
}

/// Versioned request wrapper (protocol v2).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestEnvelope {
    pub protocol: u16,
    pub id: u64,
    pub request: Request,
}

/// Versioned response wrapper (protocol v2). Exactly one of `response` or
/// `error` is set.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResponseEnvelope {
    pub protocol: u16,
    pub id: u64,
    #[serde(default)]
    pub response: Option<Response>,
    #[serde(default)]
    pub error: Option<IpcErrorPayload>,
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
    let payload = read_raw_frame(reader)?;
    Ok(serde_json::from_slice(&payload)?)
}

/// Reads one length-prefixed payload, rejecting zero-length and oversized
/// frames before allocating the buffer.
pub fn read_raw_frame<R: Read>(reader: &mut R) -> Result<Vec<u8>, IpcError> {
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf)?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 {
        return Err(IpcError::Serde(serde::de::Error::custom("empty frame")));
    }
    if len > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload)?;
    Ok(payload)
}

/// Decodes a request frame. Accepts both the v2 envelope and legacy v1 bare
/// `Request` frames (which get id `0`).
pub fn decode_request(bytes: &[u8]) -> Result<(u64, Request), IpcError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    let is_envelope = value.get("protocol").is_some()
        && value.get("id").is_some()
        && value.get("request").is_some();
    if is_envelope {
        let env: RequestEnvelope = serde_json::from_value(value)?;
        if env.protocol > PROTOCOL_VERSION {
            return Err(IpcError::UnsupportedProtocol(env.protocol));
        }
        Ok((env.id, env.request))
    } else {
        let req: Request = serde_json::from_value(value)?;
        Ok((0, req))
    }
}

/// Encodes a response envelope for the given request id.
pub fn encode_response(
    id: u64,
    result: Result<Response, IpcErrorPayload>,
) -> Result<Vec<u8>, IpcError> {
    let (response, error) = match result {
        Ok(r) => (Some(r), None),
        Err(e) => (None, Some(e)),
    };
    let env = ResponseEnvelope {
        protocol: PROTOCOL_VERSION,
        id,
        response,
        error,
    };
    let payload = serde_json::to_vec(&env)?;
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    Ok(payload)
}

/// Writes an already-encoded payload with its 4-byte little-endian length prefix.
pub fn write_raw_frame<W: Write>(writer: &mut W, payload: &[u8]) -> Result<(), IpcError> {
    if payload.len() > MAX_FRAME_BYTES {
        return Err(IpcError::FrameTooLarge(payload.len()));
    }
    writer.write_all(&(payload.len() as u32).to_le_bytes())?;
    writer.write_all(payload)?;
    writer.flush()?;
    Ok(())
}

/// Decodes a response frame (v2 envelope or legacy v1 bare `Response`).
pub fn decode_response(bytes: &[u8]) -> Result<Response, IpcError> {
    let value: serde_json::Value = serde_json::from_slice(bytes)?;
    if value.get("protocol").is_some() && value.get("id").is_some() {
        let env: ResponseEnvelope = serde_json::from_value(value)?;
        if env.protocol > PROTOCOL_VERSION {
            return Err(IpcError::UnsupportedProtocol(env.protocol));
        }
        if let Some(err) = env.error {
            return Err(IpcError::Agent {
                code: err.code,
                message: err.message,
            });
        }
        return env.response.ok_or_else(|| {
            IpcError::Serde(serde::de::Error::custom("response envelope has no body"))
        });
    }
    Ok(serde_json::from_value(value)?)
}

/// Monotonic request id source shared by all outgoing calls in this process.
fn next_request_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn exchange<S: Read + Write>(
    stream: &mut S,
    req: &Request,
    _timeout: Duration,
) -> Result<Response, IpcError> {
    let id = next_request_id();
    let env = RequestEnvelope {
        protocol: PROTOCOL_VERSION,
        id,
        request: req.clone(),
    };
    write_frame(stream, &env)?;
    let payload = read_raw_frame(stream).map_err(map_timeout)?;
    let resp = decode_response(&payload).map_err(|e| match e {
        IpcError::Io(_) => IpcError::Timeout,
        other => other,
    })?;
    Ok(resp)
}

fn map_timeout(e: IpcError) -> IpcError {
    match e {
        IpcError::Io(io)
            if matches!(
                io.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
            ) =>
        {
            IpcError::Timeout
        }
        other => other,
    }
}

/// Send a single request over a connected platform stream with a hard read
/// timeout. Used by the platform-specific `send_request` helpers and tests.
pub fn call_stream<S: Read + Write>(
    stream: &mut S,
    req: &Request,
    timeout: Duration,
) -> Result<Response, IpcError> {
    exchange(stream, req, timeout)
}

/// Send a single length-prefixed request over the platform IPC endpoint.
#[cfg(unix)]
pub fn send_request(
    endpoint: &str,
    req: &Request,
    timeout: Duration,
) -> Result<Response, IpcError> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(endpoint).map_err(|e| map_timeout(IpcError::Io(e)))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    exchange(&mut stream, req, timeout)
}

/// Send a single length-prefixed request over the Windows Named Pipe.
#[cfg(windows)]
pub fn send_request(
    endpoint: &str,
    req: &Request,
    timeout: Duration,
) -> Result<Response, IpcError> {
    let mut stream = win_pipe::NamedPipeStream::connect(endpoint, timeout)
        .map_err(|e| map_timeout(IpcError::Io(e)))?;
    exchange(&mut stream, req, timeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn envelope_roundtrip_preserves_request_id() {
        let env = RequestEnvelope {
            protocol: PROTOCOL_VERSION,
            id: 42,
            request: Request::Search {
                query: "tag:ops".into(),
                limit: 10,
            },
        };
        let mut buf = Vec::new();
        write_frame(&mut buf, &env).unwrap();
        let payload = read_raw_frame(&mut Cursor::new(&buf)).unwrap();
        let (id, req) = decode_request(&payload).unwrap();
        assert_eq!(id, 42);
        assert!(matches!(req, Request::Search { limit: 10, .. }));
    }

    #[test]
    fn legacy_v1_request_is_still_accepted() {
        let mut buf = Vec::new();
        write_frame(&mut buf, &Request::Ping).unwrap();
        let payload = read_raw_frame(&mut Cursor::new(&buf)).unwrap();
        let (id, req) = decode_request(&payload).unwrap();
        assert_eq!(id, 0);
        assert!(matches!(req, Request::Ping));
    }

    #[test]
    fn future_protocol_version_is_rejected() {
        let env = RequestEnvelope {
            protocol: PROTOCOL_VERSION + 1,
            id: 1,
            request: Request::Ping,
        };
        let bytes = serde_json::to_vec(&env).unwrap();
        assert!(matches!(
            decode_request(&bytes),
            Err(IpcError::UnsupportedProtocol(_))
        ));
    }

    #[test]
    fn oversized_length_prefix_is_rejected_before_allocation() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&((MAX_FRAME_BYTES + 1) as u32).to_le_bytes());
        assert!(matches!(
            read_raw_frame(&mut Cursor::new(&buf)),
            Err(IpcError::FrameTooLarge(_))
        ));
    }

    #[test]
    fn empty_and_malformed_frames_are_rejected() {
        assert!(read_raw_frame(&mut Cursor::new([0u8, 0, 0, 0])).is_err());
        assert!(decode_request(b"{not json").is_err());
        // A truncated payload (length says 10, only 2 bytes present).
        let mut buf = Vec::new();
        buf.extend_from_slice(&10u32.to_le_bytes());
        buf.extend_from_slice(b"{}");
        assert!(read_raw_frame(&mut Cursor::new(&buf)).is_err());
    }

    #[test]
    fn error_envelope_decodes_to_structured_agent_error() {
        let payload =
            encode_response(7, Err(IpcErrorPayload::new("not_found", "no note"))).unwrap();
        let err = decode_response(&payload).unwrap_err();
        match err {
            IpcError::Agent { code, message } => {
                assert_eq!(code, "not_found");
                assert_eq!(message, "no note");
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn stream_exchange_roundtrip() {
        // In-process duplex socket pair emulating one agent connection.
        let (mut client, mut server) = std::os::unix::net::UnixStream::pair().unwrap();
        let handle = std::thread::spawn(move || {
            let payload = read_raw_frame(&mut server).unwrap();
            let (id, req) = decode_request(&payload).unwrap();
            assert!(matches!(req, Request::Ping));
            let resp = encode_response(
                id,
                Ok(Response::Pong {
                    version: "test".into(),
                    agent_pid: 1,
                    paused: false,
                    noted_count: 0,
                }),
            )
            .unwrap();
            write_raw_frame(&mut server, &resp).unwrap();
        });
        let resp = call_stream(&mut client, &Request::Ping, Duration::from_secs(2)).unwrap();
        handle.join().unwrap();
        assert!(matches!(resp, Response::Pong { .. }));
    }
}
