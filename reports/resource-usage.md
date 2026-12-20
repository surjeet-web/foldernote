# Resource usage profile (RAM and CPU)

Measured on 2026-12-21 on the Intel build host (Intel Core i9-9980HK, macOS
14.8.7 x86_64) using the 1.1 x64 release bundle
(`dist/macos-x64/FolderNote.app`). Raw samples: `reports/resource-usage.raw.json`.

## Method

- `fn-agent` was started with a fresh temporary database and test socket; the
  installed FolderNote in `/Applications` was left untouched.
- RSS was sampled every 5 s with `ps -o rss`; CPU % is the delta of cumulative
  process CPU time (`ps -o time`) divided by the elapsed wall-clock window.
- For the UI run, new WebKit XPC helper PIDs spawned after launch were tracked
  alongside the `FolderNote` and `fn-agent` processes. WebKit helpers are shared
  system services, so their PIDs are attributed by launch time.
- The 10,000-note database was seeded with
  `cargo run --release -p fn-store --example seed_soak -- <db> 10000`
  (15 MB DB; 2 tags and a version snapshot per note).

## Results

| Scenario (60 s steady-state window) | Process | RSS avg | RSS peak | CPU avg |
| --- | --- | ---: | ---: | ---: |
| Agent idle, empty DB | `fn-agent` | 14.6 MB | 14.8 MB | **0.90%** |
| Agent idle, 10,000 notes | `fn-agent` | 37.0 MB | 38.7 MB | **1.08%** |
| UI + agent idle, 10,000 notes (after 10 s settle) | `FolderNote` UI | 86.3 MB | 86.5 MB | **1.01%** |
| | WebKit WebContent | 49.2 MB | 49.6 MB | **0.57%** |
| | WebKit Networking | 8.9 MB | 8.9 MB | **0.00%** |
| | WebKit GPU | 32.4 MB | 32.4 MB | **0.10%** |
| | `fn-agent` | 48.1 MB | 63.8 MB | **1.95%** |
| **Total, UI + agent, 10k notes** | 5 processes | — | **241.2 MB RSS** | **3.63%** |

### Search burst on 10,000 notes

30 sequential `fnote search` CLI calls (5 queries × 6, limit 20) while the agent
held the 10k database:

| Metric | Value |
| --- | ---: |
| Wall time for 30 queries | 2.55 s |
| Latency avg / p50 / p95 (includes CLI process start + IPC) | 84.9 ms / 84.7 ms / 102.0 ms |
| Agent CPU during burst | 90.7% |
| Agent RSS peak during burst | 41.4 MB |

## Interpretation

- **Always-on background cost is small:** ~15 MB and <1% CPU with an empty
  library; ~39 MB and ~1.1% CPU with 10,000 notes. This is the process that runs
  continuously for hover/Peek, IPC, backups and sync.
- **The system WebView dominates memory.** The `FolderNote` process plus three
  WebKit helpers account for ~177 MB of the ~241 MB summed RSS. RSS sums
  double-count shared framework pages, so physical memory is lower.
- **Idle CPU is low (~3.6% summed, and helpers are mostly 0%).** The UI sample
  was taken after 10 s of settle; an earlier 13 s startup sample showed the UI
  process at ~4.9% CPU and WebKit helpers at ~4.5% combined while first render
  and initial data loading were still settling.
- **Agent memory grows with the library**: SQLite page cache, FTS index pages
  and cached folder paths explain the ~15 MB → ~39–64 MB difference. Even the
  upper figure is modest for 10k notes.
- **Search is CPU-bound during bursts** (~91% agent CPU for 30 back-to-back
  queries, ~85 ms each including CLI spawn). Normal interactive searches are
  isolated and sub-100 ms; there is no continuous indexing loop running.
- **Peek Card adds no WebView.** It is rendered by the native agent window
  (macOS `NSPanel`, Windows layered Win32 window), so hovering does not create
  another WebKit/WebView2 process.
- **Cleanup:** no test WebKit helper processes remained after the UI was closed.

## Caveats

- RSS is resident set size, not proportional/physical footprint; summing
  processes overcounts shared libraries.
- The measured UI binary is the 1.1 x64 release slice built before the final
  tray-icon addition; that adds a small tray icon and menu, not a new webview.
- Windows RAM/CPU was not measured on this macOS host. Windows uses WebView2,
  whose runtime has a similar multi-process helper model.
- This is a single-machine, single-run profile over 60 s windows, not a
  long-duration leak soak or an Instruments allocation trace. No 1.0 vs 1.1
  RAM/CPU A/B comparison was made.
