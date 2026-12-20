# FolderNote — Full Multi-Phase Codebase (v1.0)

Complete Cargo workspace implementing **Phases 0, 1, 2, and 3** of the FolderNote Product & Technical Design Document.

## Crates & Components

| Path | Phase | Purpose |
| --- | --- | --- |
| `crates/fn-core` | 1–2 | Models, templates, checklist progress, query parser (`tag:`, `status:`, `path:`, `before:`), exclusion rules, `.foldernote.md` sidecar, privacy gates |
| `crates/fn-ipc` | 0–2 | Length-prefixed JSON IPC protocol (100 ms shell timeout, max 4 MiB frame) |
| `crates/fn-store` | 1–2 | SQLite schema (`folder`, `note`, `draft`, `tag`, `note_tag`, `note_version`, `stats_cache`, `note_fts`), manual transactional FTS5 sync, private-note exclusion, unified diffs, backups, JSON/CSV/MD/HTML export |
| `crates/fn-watch` | 1–2 | Folder stats worker, `.foldernote.md` sidecar mirror, Windows `desktop.ini` mirror (skips `.git` & exclusions), macOS Finder Comment AppleScript builder, `volume_uuid` & `file_id` hooks |
| `crates/fn-hover` | 0–1 | `DwellTracker` (4 px / 600 ms, top-left origin matching `CGEvent` & `GetCursorPos`) and native Peek Card rendering contract |
| `crates/fn-sync` | 3 | ChaCha20-Poly1305 + Argon2id encrypted change-file engine for user-chosen cloud/NAS folders |
| `crates/fn-ai` | 3 | Opt-in on-device draft assist reading file names and extensions only (never contents) |
| `crates/fn-agent` | 0–3 | Background daemon wiring store, watch, hover, ai, and Unix socket / named pipe IPC |
| `crates/fn-cli` | 2 | `fnote` CLI companion (`set`, `get`, `search`, `list`, `delete`, `stats`, `export`, `draft-assist`, `orphans`) |
| `crates/fn-shell-win` | 0–2 | Panic-isolated Windows `cdylib` stub, sparse MSIX `AppxManifest.xml` |
| `mac/FinderSyncExt` | 0–2 | Sandboxed Swift Finder Sync extension shim with template icon, badges, and App Group socket IPC |
| `fn-ui` | 1–2 | On-demand Tauri 2 config + self-contained UI (`dist/index.html`) |
| `locales/` | 2 | Fluent translations (`en/main.ftl`, `hi/main.ftl`) |
| `.github/workflows/ci.yml` | 0–3 | macOS & Windows CI matrix |

## Build & Test (on a machine with Rust)

```bash
cargo test --workspace
cargo run -p fn-agent -- --db foldernote.db --socket /tmp/foldernote.sock
cargo run -p fn-cli -- --socket /tmp/foldernote.sock set /tmp/demo "Client assets" --tag client --status Active
cargo run -p fn-cli -- --socket /tmp/foldernote.sock search "tag:client"
```

## Platform Wiring Notes

- **macOS (`macos-latest`):** Wire `CGEvent` + `AXUIElementCopyElementAtPosition`, non-activating `NSPanel`, `getattrlist(ATTR_VOL_UUID)`, and `LocalAuthentication` Touch ID. Load `mac/FinderSyncExt` in Xcode and test badge coexistence with iCloud/Dropbox/OneDrive.
- **Windows (`windows-latest`):** Wire `windows-rs` `IExplorerCommand`, `IUIAutomation::ElementFromPoint` + `IShellWindows`, layered window Peek Card, `CreateNamedPipeW`, `GetVolumeNameForVolumeMountPointW`, and `UserConsentVerifier` Windows Hello.
