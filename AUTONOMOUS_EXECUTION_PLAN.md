# Autonomous Execution Plan, Phase 01

Baseline at start: `main` = `origin/main` = `84c7208` (M3.6), clean working tree. Toolchain on this machine: rustc 1.98.0, Flutter 3.47.2, Dart 3.13.2, `gh` 2.106.1, cargo-deny 0.22.3, cargo-ndk with NDK 28.2.13676358. Everything runs on Windows 11 with NTFS.

Rules for this program: statuses are `NOT_STARTED`, `IN_PROGRESS`, `IMPLEMENTED`, `TESTED`, `VERIFIED`, `BLOCKED`, `DEFERRED`. `VERIFIED` means a check that is independent of the code that was written (a second tool, a real process, a real device or CI), and is never claimed without it. Nothing is called complete because code exists.

Standing constraints kept from earlier milestones: no Telegram production use (the compliance gate stays closed), no real personal account or data, no invented secrets or signing keys, no publishing, no force-push, no claim about a platform that only compiled.

## Stages
| Stage | Content | Exit criterion |
|---|---|---|
| 0 | Baseline, tracking documents | This plan and the status file exist |
| 1 | M3.7 reliability and security hardening | No known critical or high defect in the tested scope |
| 2 | M3.8 performance and scalability | Causes of the HD-3 degradation understood and addressed |
| 3 | M4 cryptography, keys, SQLite at-rest, recovery manifest | Implemented, not only documented |
| 4 | M5 Flutter application and Rust bridge | End-to-end Local Disk journeys on Windows and Android |
| 5 | M6 CI/CD, cross-platform validation, release preparation | Reproducible builds, green CI, evidence per platform level |
| 6 | End-to-end validation | Acceptance matrix complete |
| 7 | Independent audit | Findings recorded and fixed or listed |
| 8 | Owner review package | The nine `FINAL_*.md` documents |

## Task list (IDs are used in the status file, the log and the commits)
### Stage 1: M3.7
| ID | Task |
|---|---|
| H-1 | Local Disk path safety: links, junctions, reparse points, parent replacement, TOCTOU, identity changes. Adversarial tests |
| H-2 | Download recovery: the crash window between verify, publish, SQLite update and job completion. Regression tests at every transition |
| H-3 | Ownership-aware rollback and publication (`files.rs`, `provider.rs`, `trash.rs`) |
| H-4 | Worker pool reliability (`pool.rs`): partial creation, zero workers, shutdown, cancellation, wakers, bounded waiters |
| H-5 | Real process-kill crash harness over disk-backed SQLite and files |
| H-6 | Other M3 review items: last valid copy, cancellation, retry, idempotency, leases, physical removal, replication, size validation, concurrent imports, transactions, corrupted metadata, trash orphans |
### Stage 2: M3.8
| ID | Task |
|---|---|
| P-1 | Profile import and rescan (queries per file, plans, indexes, transactions, traversal, hashing, allocation, locks) |
| P-2 | Optimize what the measurements support, benchmark 1K, 10K, 100K (and 500K where practical), before and after |
### Stage 3: M4
| ID | Task |
|---|---|
| C-1 | Envelope format, AES-256-GCM streaming, per-file DEK, nonce ledger, known-answer and tamper tests |
| C-2 | Key hierarchy, recovery phrase, wrap, rotation, wrong-key and key-unavailable handling, recovery state machine |
| C-3 | Platform keystore adapters: Windows first, Android second. Linux and Apple prepared, not claimed |
| C-4 | SQLite at-rest decision from evidence (SQLCipher or an alternative), migration, backup, wrong key |
| C-5 | Recovery manifest: export, validate, import into a fresh install, tamper and interruption tests |
| C-6 | Security tests: canary logs, temp-file cleanup, fuzzing of parsers |
### Stage 4: M5
| ID | Task |
|---|---|
| U-1 | `pcs-core-api` and the Flutter Rust Bridge, DTOs, events, cancellation, panic containment |
| U-2 | Application: the twelve areas, Windows and Android layouts |
| U-3 | File operations, search, tags, collections, favorites, cache and previews |
| U-4 | Telegram adapter architecture and mock contract tests only, provider disabled |
### Stage 5: M6
| ID | Task |
|---|---|
| R-1 | GitHub Actions: fast, extended, scheduled. Concurrency, caching, matrix |
| R-2 | Dependabot, supply-chain checks, secret scanning |
| R-3 | Windows and Android builds and tests, emulator evidence kept apart from device evidence |
| R-4 | Release preparation: versioning, packaging, notices, user documentation |
### Stages 6 to 8
| ID | Task |
|---|---|
| E-1 | End-to-end journeys and the acceptance matrix |
| A-1 | Independent audit |
| O-1 | Final review package |

## Honest scope note
This program is very large. Work proceeds in the order above and each stage ends with a commit and a push. If time or an external dependency runs out before a stage is done, the status file states exactly what was reached, and nothing later is claimed. Items that need the owner (Telegram authorization, signing keys, store publishing, physical devices) are collected for `FINAL_OWNER_DECISIONS.md`.
