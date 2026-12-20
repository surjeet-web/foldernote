//! Minimal UTCP (Universal Tool Calling Protocol) manual server for FolderNote.
//!
//! Serves a discovery manual at `GET http://127.0.0.1:47810/utcp` and lets AI
//! agents call FolderNote tools directly via `POST /tools/<name>`.

use super::AgentState;
use fn_ipc::Request;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const UTCP_ADDR: &str = "127.0.0.1:47810";
const BASE_URL: &str = "http://127.0.0.1:47810";

fn expand_path(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}/{rest}");
        }
    }
    p.to_string()
}

fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("missing required argument '{key}'"))
}

fn save_request_from_json(args: &Value) -> Result<Request, String> {
    let raw_path = str_arg(args, "path")?;
    let path = expand_path(&raw_path);
    let title = args
        .get("title")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Untitled")
                .to_string()
        });
    let summary = args
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let body_md = args
        .get("body_md")
        .or_else(|| args.get("body"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let status = args
        .get("status")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let color = args
        .get("color")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let tags: Vec<String> = args
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let pinned = args
        .get("pinned")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let private = args
        .get("private")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let review_at = args.get("review_at").and_then(|v| v.as_i64());
    Ok(Request::SaveNote {
        path,
        volume_uuid: String::new(),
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

fn tool(name: &str, description: &str, tags: &[&str], inputs: Value) -> Value {
    json!({
        "name": name,
        "description": description,
        "tags": tags,
        "inputs": inputs,
        "tool_call_template": {
            "call_template_type": "http",
            "url": format!("{BASE_URL}/tools/{name}"),
            "http_method": "POST",
            "content_type": "application/json"
        }
    })
}

pub fn manual() -> Value {
    let note_props = json!({
        "type": "object",
        "properties": {
            "path": {"type": "string", "description": "Absolute folder path (or ~/...)"},
            "title": {"type": "string", "description": "Title (defaults to the folder name)"},
            "summary": {"type": "string", "description": "One-line summary shown on hover"},
            "body_md": {"type": "string", "description": "Markdown body / notes / checklists"},
            "status": {"type": "string", "description": "Active, Waiting, Archive or Delete-later"},
            "tags": {"type": "array", "items": {"type": "string"}},
            "pinned": {"type": "boolean"},
            "private": {"type": "boolean", "description": "Private notes are excluded from FTS, sidecars and exports"}
        },
        "required": ["path"]
    });
    json!({
        "manual_version": "1.0.0",
        "utcp_version": "1.0.1",
        "name": "foldernote",
        "description": "Local FolderNote notes: write many folder docs, search folders, list orphans, export and check licenses. Everything runs locally.",
        "tools": [
            tool("save_note", "Create or update a FolderNote for a folder.", &["foldernote", "write"], note_props.clone()),
            tool("bulk_save_notes", "Create or update many FolderNotes in one call.", &["foldernote", "write", "bulk"], json!({
                "type": "object",
                "properties": {"notes": {"type": "array", "items": note_props}},
                "required": ["notes"]
            })),
            tool("get_note", "Fetch a folder's FolderNote by path.", &["foldernote", "read"], json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string"},
                    "include_private_unlocked": {"type": "boolean", "default": false}
                },
                "required": ["path"]
            })),
            tool("search_notes", "Full-text search across notes. Supports tag:, status: and path: filters.", &["foldernote", "search"], json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "e.g. 'invoice tag:finance status:Active'"},
                    "limit": {"type": "integer", "default": 25}
                },
                "required": ["query"]
            })),
            tool("list_notes", "List annotated folders, optionally filtered by tag or status.", &["foldernote", "search"], json!({
                "type": "object",
                "properties": {
                    "tag": {"type": "string"},
                    "status": {"type": "string"},
                    "limit": {"type": "integer", "default": 50}
                }
            })),
            tool("delete_note", "Delete a FolderNote (the folder itself is not touched).", &["foldernote", "write"], json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            })),
            tool("list_orphans", "List annotated folders whose paths no longer exist on disk.", &["foldernote", "search"], json!({"type": "object", "properties": {}})),
            tool("activity_summary", "Get dashboard counts: total notes, private notes, orphans and 14-day activity.", &["foldernote", "read"], json!({"type": "object", "properties": {}})),
            tool("draft_assist", "Generate a one-line summary from a folder's sanitized filenames only (never contents).", &["foldernote", "ai"], json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            })),
            tool("export_notes", "Export notes as json, csv, md or html.", &["foldernote", "read"], json!({
                "type": "object",
                "properties": {
                    "format": {"type": "string", "enum": ["json", "csv", "md", "html"], "default": "json"},
                    "include_private": {"type": "boolean", "default": false}
                }
            })),
            tool("license_status", "Check offline license activation status.", &["foldernote", "license"], json!({"type": "object", "properties": {}})),
            tool("activate_license", "Verify and activate an offline Ed25519 license key.", &["foldernote", "license"], json!({
                "type": "object",
                "properties": {"key": {"type": "string"}},
                "required": ["key"]
            })),
            tool("list_widgets", "List built-in tooltip widgets and all custom AI-agent-built widgets.", &["foldernote", "widgets"], json!({"type": "object", "properties": {}})),
            tool("create_widget", "Create or update a custom tooltip/folder widget. Body supports {{title}}, {{path}}, {{status}}, {{tags}} placeholders.", &["foldernote", "widgets", "write"], json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "Unique widget slug, e.g. deploy-links"},
                    "name": {"type": "string", "description": "Display name"},
                    "icon": {"type": "string", "description": "Short emoji/symbol icon"},
                    "label": {"type": "string", "description": "Bold heading shown in tooltip"},
                    "body": {"type": "string", "description": "Text content (supports {{title}}, {{path}}, {{status}}, {{tags}})"},
                    "enabled": {"type": "boolean", "default": true},
                    "scope_tag": {"type": "string", "description": "Optional tag filter — only show on folders with this tag"}
                },
                "required": ["id", "label", "body"]
            })),
            tool("delete_widget", "Delete a custom widget by id.", &["foldernote", "widgets", "write"], json!({
                "type": "object",
                "properties": {"id": {"type": "string"}},
                "required": ["id"]
            })),
            tool("backup_now", "Run an immediate backup to the local rolling mirror and connected iCloud Drive / custom sync folder.", &["foldernote", "sync", "backup"], json!({
                "type": "object",
                "properties": {"include_private": {"type": "boolean", "default": false}}
            }))
        ]
    })
}

pub fn dispatch(state: &Arc<Mutex<AgentState>>, name: &str, args: &Value) -> Value {
    if name == "bulk_save_notes" {
        let notes = args
            .get("notes")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        if notes.is_empty() {
            return json!({"type": "error", "message": "notes[] must contain at least one note"});
        }
        let mut results = Vec::new();
        for item in &notes {
            match save_request_from_json(item) {
                Ok(req) => {
                    let resp = {
                        let mut st = state.lock().unwrap();
                        st.handle(req)
                    };
                    results.push(serde_json::to_value(resp).unwrap_or(Value::Null));
                }
                Err(e) => results.push(json!({"type": "error", "message": e})),
            }
        }
        return json!({"type": "bulk_result", "results": results});
    }

    let req_result: Result<Request, String> = match name {
        "save_note" => save_request_from_json(args),
        "get_note" => str_arg(args, "path").map(|p| Request::GetNote {
            path: expand_path(&p),
            include_private_unlocked: args
                .get("include_private_unlocked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }),
        "search_notes" => str_arg(args, "query").map(|query| Request::Search {
            query,
            limit: args.get("limit").and_then(|v| v.as_u64()).unwrap_or(25) as usize,
        }),
        "list_notes" => Ok(Request::ListNotes {
            tag: args
                .get("tag")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            status: args
                .get("status")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(str::to_string),
            limit: args.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize,
        }),
        "delete_note" => str_arg(args, "path").map(|p| Request::DeleteNote {
            path: expand_path(&p),
        }),
        "list_orphans" => Ok(Request::ListOrphans),
        "activity_summary" => Ok(Request::ActivitySummary),
        "draft_assist" => str_arg(args, "path").map(|p| Request::DraftAssist {
            path: expand_path(&p),
        }),
        "export_notes" => Ok(Request::ExportAll {
            format: args
                .get("format")
                .and_then(|v| v.as_str())
                .unwrap_or("json")
                .to_string(),
            include_private: args
                .get("include_private")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }),
        "license_status" => Ok(Request::LicenseStatus),
        "activate_license" => str_arg(args, "key").map(|key| Request::ActivateLicense { key }),
        "list_widgets" => Ok(Request::ListWidgets),
        "create_widget" => (|| -> Result<Request, String> {
            let id = str_arg(args, "id")?;
            let label = str_arg(args, "label")?;
            let body = str_arg(args, "body")?;
            let name = args
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(&label)
                .to_string();
            let icon = args
                .get("icon")
                .and_then(|v| v.as_str())
                .unwrap_or("✦")
                .to_string();
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let scope_tag = args
                .get("scope_tag")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            Ok(Request::UpsertWidget {
                widget: fn_core::CustomWidget {
                    id,
                    name,
                    icon,
                    label,
                    body,
                    enabled,
                    scope_tag,
                },
            })
        })(),
        "delete_widget" => str_arg(args, "id").map(|id| Request::DeleteWidget { id }),
        "backup_now" => Ok(Request::BackupNow {
            include_private: args
                .get("include_private")
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }),
        other => Err(format!("unknown tool '{other}'")),
    };

    match req_result {
        Ok(req) => {
            let resp = {
                let mut st = state.lock().unwrap();
                st.handle(req)
            };
            serde_json::to_value(resp).unwrap_or_else(|e| json!({"error": e.to_string()}))
        }
        Err(e) => json!({"type": "error", "message": e}),
    }
}

fn write_response(stream: &mut TcpStream, status: &str, body: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: content-type\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn handle_conn(mut stream: TcpStream, state: Arc<Mutex<AgentState>>) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() > 64 * 1024 {
            return write_response(
                &mut stream,
                "431 Request Header Fields Too Large",
                r#"{"error":"headers too large"}"#,
            );
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
    };

    let header_text = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = header_text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_uppercase();
    let target = parts.next().unwrap_or("/").to_string();

    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    if content_length > 4 * 1024 * 1024 {
        return write_response(
            &mut stream,
            "413 Payload Too Large",
            r#"{"error":"payload too large"}"#,
        );
    }
    let mut body = buf[header_end..].to_vec();
    while body.len() < content_length {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    if method == "OPTIONS" {
        let resp = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Headers: content-type\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        stream.write_all(resp.as_bytes())?;
        return stream.flush();
    }

    if method == "GET" && (target == "/utcp" || target == "/utcp/" || target == "/utcp.json") {
        return write_response(&mut stream, "200 OK", &manual().to_string());
    }
    if method == "GET" && (target == "/" || target == "/health") {
        let info = json!({
            "name": "FolderNote UTCP server",
            "manual": format!("{BASE_URL}/utcp"),
            "tools": manual()["tools"].as_array().map(|a| a.iter().filter_map(|t| t["name"].as_str().map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default()
        });
        return write_response(&mut stream, "200 OK", &info.to_string());
    }
    if method == "POST" && target.starts_with("/tools/") {
        let name = target.trim_start_matches("/tools/");
        let name = name.split('?').next().unwrap_or(name);
        let args: Value = if body.is_empty() {
            json!({})
        } else {
            match serde_json::from_slice(&body) {
                Ok(v) => v,
                Err(e) => {
                    return write_response(
                        &mut stream,
                        "400 Bad Request",
                        &json!({"error": format!("invalid JSON: {e}")}).to_string(),
                    );
                }
            }
        };
        let result = dispatch(&state, name, &args);
        return write_response(&mut stream, "200 OK", &result.to_string());
    }

    write_response(&mut stream, "404 Not Found", r#"{"error":"not found"}"#)
}

pub fn serve(state: Arc<Mutex<AgentState>>) {
    let listener = match TcpListener::bind(UTCP_ADDR) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[fn-agent] UTCP server disabled ({UTCP_ADDR}): {e}");
            return;
        }
    };
    eprintln!("[fn-agent] UTCP manual: {BASE_URL}/utcp");
    for stream in listener.incoming().flatten() {
        let st = Arc::clone(&state);
        std::thread::spawn(move || {
            let _ = handle_conn(stream, st);
        });
    }
}
