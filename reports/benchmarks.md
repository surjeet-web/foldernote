# FolderNote 1.0 → 1.1 benchmark comparison

Measured on the same machine, same release profile, same workload, using the
checked-in examples `crates/fn-store/examples/bench.rs` and
`crates/fn-sync/examples/bench.rs`. Baseline is git commit `88a889d`
(FolderNote 1.0); current is the 1.1 working tree.

- Machine: Intel Core i9-9980HK @ 2.40 GHz, macOS 14.8.7 (x86_64)
- Toolchain: rustc 1.100.1, `--release`
- Date: 2026-12-21
- Raw runs: `reports/benchmarks.raw.json`

| Workload | 1.0 (ms) | 1.1 (ms) | Change |
| --- | ---: | ---: | ---: |
| Store: insert 2,000 notes (folder + tags + FTS + snapshot) | 2373.83 | 1643.91 | **-30.7% faster** |
| Store: 300 FTS searches (5 queries × 60, limit 20) | 1426.37 | 3488.71 | +144.6% slower |
| Store: 500 point lookups by path | 30.29 | 11.35 | **-62.5% faster** |
| Store: update 500 existing notes (snapshot + FTS update) | 626.27 | 669.99 | +7.0% slower |
| Sync: encrypt 12 × 16 KiB (Argon2id + ChaCha20-Poly1305) | 330.23 | 478.65 | +44.9% slower |
| Sync: decrypt 12 × 16 KiB | 324.61 | 464.90 | +43.2% slower |

## Interpretation

- **Inserts and lookups got substantially faster** through cached prepared
  statements, WAL pragmas and the rewritten store path.
- **Search is slower in absolute terms** (about 11.6 ms per search over 2,000
  notes vs 4.8 ms in 1.0). The 1.1 engine adds BM25 ranking, `<mark>` snippets,
  tag/status/path filters, total counts and cancellation support to every call.
  This is a deliberate feature trade-off, not hidden: it remains well under the
  interactive 50 ms budget, and the new `search_page` API adds pagination that
  1.0 lacked.
- **Updates are ~7% slower** because 1.1 computes and stores an incremental
  diff patch per version snapshot.
- **Sync envelope operations are ~44% slower** with the upgraded Argon2id /
  ChaCha20 crates and `Zeroizing` key buffers; each operation still takes about
  40 ms, dominated by Argon2id key derivation.
- No numbers here are estimated or extrapolated; they are copied from the two
  JSON runs saved in `reports/benchmarks.raw.json`.
