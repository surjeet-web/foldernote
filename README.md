# FolderNote

Local-first folder notes, project checklists and encrypted folder sync for
macOS 14+ and Windows 10/11. FolderNote pairs a background Rust agent with a
native Tauri 2 UI, a Finder Sync extension on macOS, and an Explorer shell
extension on Windows. All data stays on-device in SQLite (WAL + FTS5); sync is
end-to-end encrypted into a folder you choose (iCloud Drive, OneDrive, Dropbox,
NAS).

**Version 1.1.0** — Rust Edition 2024, Tauri 2.13.1, upgraded dependencies,
hardened storage/sync/IPC, modular vanilla web UI.

## Repository layout

| Path | Purpose |
| --- | --- |
| `crates/fn-core` | Domain models, checklists, version families, safe Markdown rendering, path-safety helpers |
| `crates/fn-store` | SQLite + FTS5 storage, additive versioned migrations, ranked/paginated search, incremental version diffs, integrity repair, backups, exports, biometric/Credential Manager helpers |
| `crates/fn-watch` | Debounced folder watcher (`notify-debouncer-full`), folder stats, atomic `.foldernote.md` sidecars, real volume UUIDs and file IDs |
| `crates/fn-hover` | Dwell tracker + native Peek Card renderers (macOS `NSPanel`/FFI, Windows layered window with Per-Monitor-V2 DPI, Shell COM + UI Automation folder resolver) |
| `crates/fn-sync` | ChaCha20-Poly1305 + Argon2id encrypted change-file engine with zeroizing buffers and atomic writes |
| `crates/fn-license` | Offline Ed25519 license verification (public key only embedded) |
| `crates/fn-ai` | Opt-in local draft assistance from file names/extensions only |
| `crates/fn-ipc` | Protocol v2 length-prefixed JSON IPC with envelopes, structured errors, timeouts; Unix sockets and per-user-DACL Windows named pipes |
| `crates/fn-agent` | Background daemon wiring store, watch, hover, sync, backups and IPC |
| `crates/fn-cli` | `fnote` CLI companion |
| `crates/fn-shell-win` | Real COM `IExplorerCommand` + `IClassFactory` Windows shell extension |
| `mac/FinderSyncExt` | Swift Finder Sync extension (preserved; macOS 14 target) |
| `fn-ui` | Tauri 2 app (`src-tauri`) + modular HTML/CSS/ES-module UI (`dist`) |
| `reports/` | Dependency report, security audit, benchmarks, SBOM, compatibility matrix, limitations |
| `scripts/` | DMG packaging, Windows installer build, UI smoke test |
| `.github/workflows/ci.yml` | macOS + Windows CI, MSRV, audit/deny, Swift typecheck, DMG/installer builds |

## Build

Prerequisites: Rust stable (core MSRV 1.91, UI MSRV 1.92 — `wry 0.58.2` needs
Rust 1.92), and on macOS Xcode command-line tools.

```bash
cargo test --workspace
cargo build --release -p fn-agent -p fn-cli
```

### macOS DMGs (x64, arm64, universal)

```bash
./build_dmg.sh all
# -> release/FolderNote-macos-{x64,arm64,universal}.dmg
# reuses cached Swift slices when present: SKIP_SWIFT=1 ./build_dmg.sh universal
```

`build_macos_app.sh` compiles both Rust targets plus the Swift Finder Sync
extension for `macOS 14.0`, combines slices with `lipo`, verifies both
architectures and signs inside-out. Pass
`CODESIGN_IDENTITY="Developer ID Application: … (TEAMID)"` for notarizable
builds (otherwise ad-hoc `-`).

### Windows installers (run on Windows)

```powershell
pwsh ./scripts/build_windows.ps1 -Arch all   # or x64 / arm64
# -> release/FolderNote-windows-{x64,arm64}-setup.exe, .msi, shell DLLs
```

Requires Rust MSVC toolchain, `cargo-tauri 2.13.1`, and NSIS/WiX (auto-fetched
by Tauri). The window shell extension is built for both MSVC architectures.

## Run (development)

```bash
cargo run -p fn-agent -- --db /tmp/foldernote.db --socket /tmp/foldernote.sock
cargo run -p fn-cli -- --socket /tmp/foldernote.sock set /tmp/demo "Client assets" --tag client --status Active
cargo run -p fn-cli -- --socket /tmp/foldernote.sock search "tag:client"
cargo tauri dev --config fn-ui/src-tauri/tauri.conf.json   # from fn-ui/src-tauri
```

## Frontend architecture

`fn-ui/dist/index.html` contains markup only. Styles live in
`css/{tokens,base,layout,components,views,enhancements}.css` imported through
`css/styles.css` cascade layers; scripts are 15 ES modules under `js/`
(`api`, `dom`, `constants`, `store`, `format`, `views`, `refresh`, `modals`,
`timer`, `actions`, `motion`, `nav`, `capabilities`, `app`). No framework,
bundler, Node runtime or build step is required. `capabilities.js` detects
cascade layers, CSS nesting, container queries, color functions, scroll-driven
animations, View Transitions, `<dialog>`, popover and the WebView engine and
degrades gracefully when a feature is missing.

## Security

- Strict Tauri CSP, `freezePrototype`, single capability (`core:default`).
- Safe Markdown rendering (raw HTML omitted, dangerous URI schemes stripped).
- Path traversal / relative / NUL / symlink-escape rejection helpers.
- ChaCha20-Poly1305 + Argon2id, fresh salt/nonce per envelope, zeroizing key and
  plaintext buffers, atomic sync writes.
- Ed25519 offline licensing; only the public key is embedded.
- Private notes are excluded from FTS, snapshots, sidecars and plaintext exports.
- Windows named pipe uses a per-user DACL and rejects remote clients.
- `cargo audit`: 0 vulnerabilities in both lockfiles; `cargo deny` policy in
  `deny.toml`.

## Documentation & reports

- [`reports/dependencies.md`](reports/dependencies.md) — dependency upgrade table and compatibility restrictions
- [`reports/security-audit.md`](reports/security-audit.md) — audit results and controls
- [`reports/benchmarks.md`](reports/benchmarks.md) — measured 1.0 vs 1.1 benchmarks
- [`reports/resource-usage.md`](reports/resource-usage.md) — measured RAM/CPU profile (idle, 10k notes, search burst)
- [`reports/sbom.cdx.json`](reports/sbom.cdx.json) — CycloneDX 1.5 SBOM (198 crates)
- [`reports/compatibility-matrix.md`](reports/compatibility-matrix.md) — platform/build/WebView matrix
- [`reports/limitations.md`](reports/limitations.md) — what is not yet verified or implemented

## Known limitations (summary)

Windows installers and runtime behaviour must be validated on a Windows host
(the workspace cross-checks cleanly for `x86_64-pc-windows-gnu`); Windows toast
notifications and standalone badge/status overlay providers are not yet wired;
macOS arm64 artifacts were cross-compiled and lipo/codesign-verified but not
launched on Apple Silicon; DMGs are ad-hoc signed; clippy emits warnings (no
errors). See `reports/limitations.md`.
