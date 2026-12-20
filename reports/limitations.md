# Remaining limitations and unverified items

1. **Windows installers were not produced here.** This machine is macOS. The
   full Rust workspace compiles for `x86_64-pc-windows-gnu` (including all
   Windows-only COM, pipe, credential, DPI and hover code), but NSIS setup EXEs
   and WiX MSI packages require a Windows host with MSVC. `scripts/build_windows.ps1`
   and the `windows-installers` CI job build x64 and ARM64 artifacts.
2. **Windows runtime not exercised.** IExplorerCommand, Explorer badges/status
   alternatives, named pipe DACL, Credential Manager, tray, registry Run key and
   hover/Peek were compile-checked only. Badge/status overlay providers are not
   yet implemented as separate COM providers; the context-menu command and
   hover Peek path are real implementations.
3. **Windows toast notifications are not wired.** The tray icon and menu exist,
   but no toast notification flow is emitted yet.
4. **Windows Explorer item resolution is best-effort.** The active tab folder
   comes from Shell COM (`IShellWindows` → `IWebBrowser2::LocationURL`), and the
   child folder under the cursor comes from UI Automation's element name. Items
   not exposed by UIA or outside the active browser window fall back to the
   active folder (or return none for non-Explorer windows).
5. **macOS arm64 artifacts were cross-compiled, not run.** x86_64 DMGs and tests
   ran on the Intel host; arm64 and universal DMGs passed `lipo` and codesign
   verification but were not launched on Apple Silicon.
6. **Ad-hoc signing only.** DMGs are signed with `-`; Developer ID signing and
   notarization require `CODESIGN_IDENTITY` and Apple credentials.
7. **Finder Sync behavior was preserved and compiled, not UI-tested** in Finder
   during this session.
8. **Clippy warnings remain.** `cargo clippy` exits 0 with warnings (mostly
   pedantic lints and legacy Objective-C FFI pointer casts in `fn-hover/macos.rs`,
   plus manifest warnings for a few unused per-crate dependencies). No errors.
9. **Benchmark regressions are real and documented**: search, update and sync
   envelope operations are slower than 1.0; see `reports/benchmarks.md`.
10. **SQLCipher feature** is still opt-in and was not built/tested here.
11. **Frontend smoke test** uses jsdom with a mocked Tauri bridge; it is not a
    real WKWebView/WebView2 end-to-end test.
12. **FolderWatcher is not yet auto-started by fn-agent**; the watcher API is
    implemented and tested, while the agent still computes stats/indexes on
    demand.
