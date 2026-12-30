# Phase 01 Status and Milestone Plan

**Phase 01 is NOT complete.** This document tracks progress by milestone. A milestone is complete only when its acceptance criteria are verified, with the evidence recorded in `docs/evidence/step5/`.

Current state: **M1 and M2 accepted** (M2 closed after the corrective checkpoint M2.6a, commit `fb5259d`; [M2 report](../evidence/step6/m2.6-large-file-and-m2-report.md)). **M3 is implemented and awaiting your review** ([m3-plan.md](m3-plan.md), decisions E-1 to E-12 approved, [M3 report](../evidence/step7/m3-report.md)). M4 and Telegram are not started.

## 1. Milestones (your Step 5 instruction)

| Milestone | Scope | Status |
|---|---|---|
| **M1** Foundation stabilization | Workspace, domain, ports, SQLite, formatting, lint, dependency boundaries, build configuration | **Checkpoint reached.** See section 3 |
| M2 | Local Disk provider | **Implemented, awaiting review.** Acceptance criteria M2-A1 to M2-A8 assessed in the [M2 report](../evidence/step6/m2.6-large-file-and-m2-report.md). Evidence per sub-checkpoint in `docs/evidence/step6/` |
| M3 | Application services and transfer engine | **Implemented, awaiting review.** Plan and decisions E-1 to E-12 approved. M3.0 (foundations, `put` hardening) and M3.1 (catalog use cases, plus an M2.5 import name-collision fix) done: [m3.0a](../evidence/step7/m3.0a-put-no-replace.md), [m3.0](../evidence/step7/m3.0-foundations.md), [m3.1](../evidence/step7/m3.1-catalog-use-cases.md). M3.2 (delete planning, logical delete, physical trash, restore and purge, crash recovery; closes T-1) done: [m3.2](../evidence/step7/m3.2-delete.md). M3.3 (transfer engine core, EN-1 to EN-15) done: [m3.3](../evidence/step7/m3.3-engine-core.md). M3.4 (reliability, startup recovery, kill matrix, RR-1 to RR-8) done: [m3.4](../evidence/step7/m3.4-reliability.md). M3.5 (replication to a second provider, RE-1 to RE-4) done: [m3.5](../evidence/step7/m3.5-replication.md). M3.6 (HD-1 4 GiB through the engine at 9.66 MiB peak, SQLite contention, large-tree import timing, final report) done: [m3.6](../evidence/step7/m3.6-headless-scale-contention.md), [M3 report](../evidence/step7/m3-report.md). See [m3-plan.md](m3-plan.md) |
| M4 | Cryptography, key hierarchy, recovery manifest | Not started |
| M5 | Flutter shell and Rust bridge | Not started |
| M6 | Android CI and Phase 01 hardening | Not started |

The workspace must build, format-check, lint clean and pass its tests at every milestone. Unrelated modules are not started in parallel.

## 2. Crate status

| Crate | Status | Contents | Tests |
|---|---|---|---|
| `pcs-domain` | **Implemented (M1 + M2 scope)** | M1 content plus NFC names, Unicode 18.0.0 default case folding (vendored, pinned), case policy, collision classification, trash states, `SourceFingerprint` | 34 unit tests |
| `pcs-ports` | **Implemented (interfaces only)** | Repository traits and `Store` unit of work, async provider contract v1, `DirectoryScan`, crypto ports, runtime ports | 1 unit test; exercised by the provider, SQLite and integration tests |
| `pcs-infra-sqlite` | **Implemented (M2 scope)** | Migrations 1 to 4 (checksums pinned), runner with backup-before-migrate and foreign-key-checked rebuilds, repositories including lookup by locator and source fingerprints | 12 repository, 10 migration, 3 name tests |
| `pcs-infra-localdisk` | **Implemented (M2)** | Managed and user-directory roots, bounded worker pool, crash-safe put, journaled trash, restore and purge, recovery scan, root identity, directory scan | 16 unit, 61 integration tests, plus 1 ignored 4 GiB test |
| `pcs-application` | **`import` only (M2.5, O-2)** | Directory import and fast and deep rescans. Everything else is M3 | Tested in `pcs-integration-tests` |
| `pcs-integration-tests` | **Test-only (D-2)** | Real SQLite and real Local Disk roots, dev-dependencies only, `publish = false` | 17 tests, plus 1 ignored 4 GiB import test |
| `pcs-testkit` | **Implemented (M2 scope)** | `block_on`, gates, counting wakers, `TestDir`, deterministic ids, clock and failpoints, `FakeProvider`, provider contract suite | 7 tests |
| `arch-lint` (tools) | **Implemented** | Rules R1 to R8 (R7 async runtimes, R8 test-only composition) | 10 tests |
| `pcs-infra-crypto` | **Stub** (M4) | – | – |
| `pcs-core-api` | **Stub** (M5) | – | – |

Stubs declare only their intended internal layering edges and **no external crates**, so the dependency graph shows only what is actually used.

## 3. M1 acceptance criteria and result

| # | Criterion | Result | Evidence |
|---|---|---|---|
| M1-1 | `cargo fmt --all --check` passes | Pass | [m1-checkpoint.md](../evidence/step5/m1-checkpoint.md) |
| M1-2 | `cargo clippy --workspace --all-targets -- -D warnings` passes | Pass | same |
| M1-3 | `cargo test --workspace` passes | Pass, 44 tests, 0 failures | same |
| M1-4 | Release build of the whole workspace on Windows | Pass | same |
| M1-5 | Dependency boundaries are machine-enforced and the enforcement is itself tested | Pass (`arch-lint`, rules R1 to R6, 7 tests) | same |
| M1-6 | No `rusqlite` type crosses `pcs-infra-sqlite` (ADR-0005) | Pass (R2 graph rule, R6 source rule on protected crates) | same |
| M1-7 | Migrations: golden v1 to latest, failure rollback, corrupted-database restore, tamper detection, refusal of newer schema | Pass | same |
| M1-8 | No secrets, credentials, build artifacts or temporary files in the commit | Pass (scan and ignore checks) | same |
| M1-9 | Build configuration is repository-owned: pinned toolchain, pinned dependency versions, `.gitattributes` line endings, no machine-specific paths in repository configuration | Pass | same |

Not part of M1, and not claimed: Android build (M6), Local Disk semantics (M2), transfer interruption (M3), crypto and recovery (M4), Flutter (M5).

## 4. Build directory (optional, machine-local)

The repository uses Cargo's default target directory `./target/` (ignored by Git). On this development machine I build with an **optional** environment variable, set per shell session only:

```powershell
$env:CARGO_TARGET_DIR = 'D:\dev\pcs-target'   # optional; keeps large build output off the system drive
```

- Nothing in the repository refers to this path: no `.cargo/config.toml`, no build script, no application logic. `arch-lint` and the tests do not depend on it.
- Without the variable, Cargo uses `./target/`. Both work.
- Rollback: delete `D:\dev\pcs-target` (build output only).

## 5. Source editing discipline (adopted after the M1 incident)

During the first Phase 01 attempt, broad PowerShell string replacements corrupted struct headers in `pcs-ports` and needed manual repair. From now on:

1. Rust sources are changed with targeted structured edits (exact-match replacements of a unique snippet) or complete, validated file rewrites. No broad scripted replacements.
2. Tool-driven rewrites are allowed only from the Rust toolchain itself (`cargo fmt`, `cargo clippy --fix` for machine-applicable lints), with a snapshot taken first and a diff checked afterwards.
3. After each logical change: format, compile the affected crate, run its tests, inspect the diff.
4. One logical change at a time.

## 6. Known items carried forward

| # | Item | Impact | When |
|---|---|---|---|
| K-1 | ADR-0018 C-1 to C-9 need your decisions. Review table in ADR-0018 | Several block M2 | Before M2 |
| K-2 | The two TDLib `.cmd` scripts in `native/tdlib/windows/` have mixed line endings in this working copy. Committed content is correct (LF). `.gitattributes` gives CRLF on future checkouts. The scripts worked as they are. | Cosmetic | Fixed automatically on next fresh checkout |
| K-3 | The pinned toolchain `1.98.0` already had the `armv7-linux-androideabi` target installed before this project (2026-11-30). I-06 was "skip". It is not used. | Informational | – |
| K-4 | `unicode-normalization` decision (C-4) affects the stored `name_normalized` values. Changing it after data exists needs a migration. | Data model | Before M2 |
| K-5 | `pcs-ports::with_write` and `with_read` rely on a closure wrapper. Measured in M3.6 with up to 32 workers and 16 readers: no cost (3.42 us against 3.87 us per call) and no error. **Recommendation: keep, close K-5** (awaiting your approval). | Design | M3 |
