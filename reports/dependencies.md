# Dependency upgrade report

Latest stable versions were resolved from the live crates.io registry on
2026-12-20. No nightly, alpha, beta or RC versions are used.

| Dependency | Previous | Latest stable | Installed | Upgrade status | Compatibility restriction |
| --- | --- | --- | --- | --- | --- |
| Rust language | Edition 2021, MSRV 1.78 | 1.100.1 stable | Edition 2024, resolver 3 | Upgraded | Core workspace MSRV **1.91** (`notify-debouncer-full 0.8` needs 1.91). Tauri UI MSRV **1.92** (`wry 0.58.2` needs 1.92). |
| tauri | 2.x (lock 2.13.1) | 2.13.1 | 2.13.1 | Current | Tauri 3 is alpha; stay on stable 2.x. Features `tray-icon`, `image-png` enabled. |
| tauri-build | 2.x (lock 2.8.1) | 2.8.1 | 2.8.1 | Current | Matches tauri 2.13.1. |
| tauri-cli | 2.x | 2.13.1 | 2.13.1 | Current | Local/CI build tool only. |
| serde | 1.0 | 1.0.230 | 1.0.230 | Current | Derive feature. |
| serde_json | 1.0 | 1.0.157 | 1.0.157 | Current | — |
| thiserror | 1.0 (lock 1.0.69) | 2.0.21 | 2.0.21 | Major upgrade | `#[error]` syntax unchanged. |
| uuid | 1.10 (lock 1.29.3) | 1.29.3 | 1.29.3 | Current | Features `v4`, `serde`. |
| clap | 4.5 (lock 4.6.10) | 4.6.10 | 4.6.10 | Current | Derive feature. |
| notify | 6.1 | 9.0.1 | 9.0.1 | Major upgrade | Requires Rust 1.91. |
| notify-debouncer-full | not direct | 0.8.0 | 0.8.0 | New direct dep | Requires Rust 1.91; replaced hand-rolled debounce. |
| walkdir | 2.5 (lock 2.5.1) | 3.1.1 | 3.1.1 | Major upgrade | — |
| ignore | 0.4 | 0.4.35 | 0.4.35 | Current | — |
| similar | 2.5 (lock 2.7.0) | 3.3.0 | 3.3.0 | Major upgrade | Text diff API. |
| comrak | 0.24 | 1.4.0 | 1.4.0 | Major upgrade | `default-features = false`; safe renderer (`render.unsafe = false`). |
| rusqlite | 0.31 | 0.44.0 | 0.44.0 | Major upgrade | Bundled SQLite; features `bundled`, `backup`, `cache`, `functions`. |
| libsqlite3-sys | 0.28 (transitive) | 0.41.0 | 0.41.0 | Transitive upgrade | Bundled C build needs a C compiler on Windows (MSVC or mingw-w64). |
| tracing | 0.1 | 0.1.45 | 0.1.45 | Current | — |
| tracing-subscriber | not direct | 0.3.24 | removed | Removed | Was unused; removed during cleanup. |
| chacha20poly1305 | 0.10 (lock 0.10.1) | 0.11.0 | 0.11.0 | Major upgrade | New `aead` key/nonce conversion API; envelope format unchanged (v1). |
| argon2 | 0.5 (lock 0.5.3) | 0.6.0 | 0.6.0 | Major upgrade | `zeroize` feature. |
| ed25519-dalek | 2.1 (lock 2.2.0) | 3.0.0 | 3.0.0 | Major upgrade | `zeroize` feature; `SigningKey` is zeroize-on-drop. |
| getrandom | 0.2 / 0.4 (transitive) | 0.4.4 | 0.4.4 | Upgraded | Used directly for nonces, salts, license minting. |
| zeroize | 1.9.2 (transitive) | 1.9.2 | 1.9.2 | Current | Direct dep for keys/passphrases. |
| blake3 | not direct | 1.8.9 | 1.8.9 | New direct dep | Content hashes and license manifest. |
| tempfile | not direct | 3.27.0 | 3.27.0 | New direct dep | Atomic sync writes and tests. |
| windows | 0.62.2 (transitive) | 0.101.0 | 0.101.0 | Major upgrade | Per-crate explicit Cargo features required; COM `#[implement]`, `Ref<'_, T>`. |
| windows-core | 0.62.2 (transitive) | 0.101.0 | 0.101.0 | Major upgrade | Used by `fn-shell-win` COM implementation. |
| base32 | 0.5 (lock 0.5.1) | 1.0.0 | 1.0.0 | Major upgrade | `RFC4648.encode/decode` API. |
| rand | 0.8 (lock 0.8.8) | 0.10.5 | removed | Removed | Replaced by `getrandom` for CSPRNG bytes. |
| sha2 | 0.10 (lock 0.10.9) | 0.11.3 | removed direct | Removed direct | Not used by remaining code; blake3 used for content hashes. |
| anyhow | 1.0 | 1.0.105 | removed | Removed | Flagged unused by clippy; removed from manifests. |
| tokio / futures / rayon / interprocess / bytes / fluent-bundle / unic-langid / secrecy | listed in 1.0 workspace | — | removed | Removed | Never referenced by any crate; stale workspace entries removed. |

## Unused/legacy notes

- `locales/` Fluent files are kept for localization content; Fluent crates are
  not currently linked.
- `fn-hover` still declares `thiserror`; clippy flags it as unused and it can be
  dropped in a follow-up.
- `Cargo.lock` files for both workspaces were regenerated and audited.
