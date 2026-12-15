# Phase 01 Status and Milestone Plan

**Phase 01 is NOT complete.** This document tracks progress by milestone. A milestone is complete only when its acceptance criteria are verified, with the evidence recorded in `docs/evidence/step5/`.

Current state: **M1 accepted** (checkpoint `05c3d9f`). **M2 conditionally approved**, waiting for the C-3 dependency approval. No M2 code exists yet.

## 1. Milestones (your Step 5 instruction)

| Milestone | Scope | Status |
|---|---|---|
| **M1** Foundation stabilization | Workspace, domain, ports, SQLite, formatting, lint, dependency boundaries, build configuration | **Checkpoint reached.** See section 3 |
| M2 | Local Disk provider | **Conditionally approved.** Designs, acceptance criteria and test cases ready ([m2-plan.md](m2-plan.md)). Implementation waits for your approval of the C-3 dependency list |
| M3 | Application services and transfer engine | Not started |
| M4 | Cryptography, key hierarchy, recovery manifest | Not started |
| M5 | Flutter shell and Rust bridge | Not started |
| M6 | Android CI and Phase 01 hardening | Not started |

The workspace must build, format-check, lint clean and pass its tests at every milestone. Unrelated modules are not started in parallel.

## 2. Crate status

| Crate | Status | Contents | Tests |
|---|---|---|---|
| `pcs-domain` | **Implemented (M1 scope)** | Ids, names, hashes, `Secret<T>`, catalog (`Owner`, `Folder`, `FileAsset`, `FileEntry`), storage (`Account`, `StorageProvider`, `StorageObject`, `EncryptionMeta`), delete scopes and plans, conflicts, key metadata and recovery state, transfer state model with guards G-1 to G-8 | 18 unit tests including a model-based random-event test |
| `pcs-ports` | **Implemented (interfaces only)** | Repository traits and `Store` unit of work, provider contract, crypto ports, runtime ports (clock, ids, random, failpoints, cancellation, device key store) | None (interfaces). Exercised through `pcs-infra-sqlite` |
| `pcs-infra-sqlite` | **Implemented (M1 scope)** | Migrations 1 and 2, migration runner with checksums, backup-before-migrate, verified backups, restore without deleting the damaged file, repositories for every port, nonce ledger | 12 repository tests, 7 migration tests |
| `arch-lint` (tools) | **Implemented** | Dependency-boundary and source rules R1 to R6 over `cargo metadata` | 7 tests (passes on the real workspace, fails on six kinds of deliberate violation) |
| `pcs-infra-localdisk` | **Stub** (M2) | Doc comment and `forbid(unsafe_code)` only | – |
| `pcs-application` | **Stub** (M3) | – | – |
| `pcs-infra-crypto` | **Stub** (M4) | – | – |
| `pcs-core-api` | **Stub** (M5) | – | – |
| `pcs-testkit` | **Stub** (filled by M2/M3) | – | – |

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
| K-5 | `pcs-ports::with_write` and `with_read` rely on a closure wrapper. Covered by repository tests. Revisit when the transfer engine adds concurrency (M3). | Design | M3 |
