# Compatibility matrix

| Platform / target | Build status | Runtime verification | Notes |
| --- | --- | --- | --- |
| macOS 14+ x86_64 | Built: `FolderNote-macos-x64.dmg`, codesign verify OK, hdiutil verify VALID | Rust unit tests pass on this Intel macOS 14.8.7 host | Swift Finder Sync extension compiled with Xcode 16.2 / Swift 6.0.3 for `x86_64-apple-macosx14.0`; DMG ad-hoc signed. |
| macOS 14+ arm64 | Built: `FolderNote-macos-arm64.dmg` (lipo slice arm64), codesign verify OK, hdiutil verify VALID | Not run on Apple Silicon hardware in this session | Binaries cross-compiled; extension cross-compiled with swiftc. |
| macOS 14+ universal | Built: `FolderNote-macos-universal.dmg`; `lipo -verify_arch x86_64 arm64` passes for FolderNote, fn-agent, fnote, FinderSyncExt | x86_64 tests; arm64 slice not executed | Ad-hoc signed. |
| Windows x64 (MSVC) | `cargo check --workspace --target x86_64-pc-windows-gnu` passes (with mingw-w64 16.2); installers scripted via Tauri NSIS/MSI | **Not run on Windows** | MSI/NSIS setup EXEs must be produced on a Windows host or CI (`windows-installers` job). |
| Windows ARM64 (MSVC) | Target installed; CI job builds `aarch64-pc-windows-msvc`; not built on this macOS host | **Not run** | ARM64 installers depend on Windows CI runner. |
| Windows GNU (cross-check) | Workspace check passes including fn-agent, fn-hover, fn-ipc, fn-shell-win, fn-store, fn-watch | Compile-only | Used as a Rust-level validation of all Windows cfg code. |
| Linux | Not a target for this release | — | Code is Unix-gated where appropriate but untested. |

## Browser / WebView feature matrix

The UI is plain HTML5/CSS/vanilla ES modules with runtime detection in
`fn-ui/dist/js/capabilities.js` (`<html data-cap-*>` and
`window.FN_CAPABILITIES`).

| Feature | Detected | Behaviour when missing |
| --- | --- | --- |
| CSS cascade layers | `CSSLayerBlockRule` / `CSSLayerStatementRule` | Base rules still apply from imported files; warning logged. |
| CSS nesting | `CSS.supports('selector(&)')` + constructed stylesheet probe | Nesting lives only in `@supports selector(&)` blocks. |
| Container queries | `CSS.supports('container-type: inline-size')` + `CSSContainerRule` | Falls back to window media/grid defaults. |
| Color functions (`color-mix`, `oklch`) | `CSS.supports` probes | Base hex variables used; enhancements skipped. |
| Scroll-driven animations | `CSS.supports('animation-timeline', 'scroll()')` | No topbar elevation animation. |
| View Transitions | `document.startViewTransition` | Instant view switch. |
| `<dialog>` | `HTMLDialogElement` + `showModal` | Existing custom modal markup remains the fallback. |
| Popover API | `'popover' in HTMLElement.prototype` | Plain positioned elements. |
| WKWebView / WebView2 / WebKit / Gecko | User-agent + engine class | Reported as `data-engine`; no engine-specific hard dependency. |
| Reduced motion | `prefers-reduced-motion` | Spring/press animations disabled. |

## Toolchain

- Rust: 1.100.1 used for builds; core MSRV 1.91.0 verified; Tauri UI MSRV 1.92.0 verified (`wry 0.58.2`).
- Tauri: 2.13.1 stable / tauri-build 2.8.1 / tauri-cli 2.13.1.
- Swift: Apple Swift 6.0.3 (Xcode 16.2) from the build machine.
- Node 24.21.0 used only for syntax checking and the jsdom smoke test; not a runtime dependency.
