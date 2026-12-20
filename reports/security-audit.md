# Security audit summary

Date: 2026-12-21. Tool: `cargo-audit` (RustSec advisory database, 1,663 advisories loaded).

## Dependency advisories

| Lockfile | Packages scanned | Result |
| --- | ---: | --- |
| `Cargo.lock` (core workspace) | 202 | **0 vulnerabilities** (exit 0) |
| `fn-ui/src-tauri/Cargo.lock` | 406 | **0 vulnerabilities** (exit 0) |

`deny.toml` adds `cargo-deny` policies: yanked crates denied, wildcard
dependencies denied, unknown registries/git sources denied, and an allow-list
of permissive licenses (MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0,
BSL-1.0, MPL-2.0, CC0-1.0, 0BSD).

## Controls implemented in 1.1

- **Tauri CSP**: `default-src 'self'; script-src 'self'; style-src 'self'
  'unsafe-inline'; img-src 'self' data: blob: asset:; connect-src 'self' ipc:
  http://ipc.localhost; media-src 'none'; object-src 'none'; base-uri 'none';
  form-action 'none'; frame-ancestors 'none'`, plus `freezePrototype: true` and a
  single allow-listed capability (`core:default`) for the `main` window.
- **Markdown safety**: `fn-core::markdown::render_markdown_safe` uses comrak's
  safe renderer (raw HTML omitted) and strips `javascript:`, `vbscript:` and
  `data:text/html` link/image schemes. HTML/CSV/MD/JSON exports route through it.
- **Path safety**: `validate_user_path`, `safe_join`, `is_within` (canonicalised,
  so symlink escapes are rejected) and `sanitize_filename`. Covered by unit tests
  including symlink escape cases.
- **Crypto**: ChaCha20-Poly1305 with a fresh 128-bit salt and 96-bit nonce per
  envelope, Argon2id KDF, `Zeroizing` key/plaintext buffers, 16 MiB envelope cap,
  unsupported-version rejection, atomic file writes via tempfile + rename.
- **Licensing**: Ed25519 offline verification; only the public key is embedded
  (`EMBEDDED_PUBKEY`). No signing private key exists in the repository or app;
  `mint_once` refuses to rerun and drops the key via zeroize-on-drop.
- **SQLite**: private notes excluded from FTS, version snapshots, sidecars and
  plaintext exports; versioned additive migrations; WAL; integrity/FTS drift
  verification and repair; `VACUUM INTO` backups.
- **IPC**: protocol v2 envelopes with request IDs, structured errors, size caps,
  zero-frame guards and hard timeouts; legacy v1 frames accepted. Windows named
  pipe uses a per-user DACL (SYSTEM + current user SID) and
  `PIPE_REJECT_REMOTE_CLIENTS`.
- **Windows Credential Manager**: encrypted-sync passphrase stored as a per-user
  generic credential via `CredWriteW`/`CredReadW`/`CredDeleteW`, with UTF-16
  buffer scrubbing after use.
- **Windows Explorer extension**: COM `IExplorerCommand` + `IClassFactory`
  implemented with `#[implement]`, CLSID/IID validation, panic isolation and
  clipboard-safe string allocation.

## Residual risks / not verified here

- No third-party penetration test or fuzzing campaign was run.
- Windows COM/pipe/Credential Manager code is compile-verified for
  `x86_64-pc-windows-gnu` only (this machine is macOS); runtime behaviour on a
  real Windows host remains to be exercised.
- macOS DMGs are ad-hoc signed; Developer ID signing + notarization require an
  Apple Developer certificate (`CODESIGN_IDENTITY`).
- The Windows toast notification flow is not yet wired; see limitations.
