# Implementation Plan (Updated Roadmap)

The spec's phase order (00 to 08, plus deferred 09) is kept. Changes are marked **Δ** and need approval. Phase 00 is expanded into spikes with measurable exit criteria.

## 1. Gates

| Gate | Condition | Blocks |
|---|---|---|
| G-0 Planning approval | You approve this documentation set and the decisions marked AQ | Any code |
| G-1 Toolchain approval | You approve install items individually (AQ-11, table in install-review-I01-I06.md). **Not yet approved.** | Spikes that need new tools |
| G-2 Compliance | Telegram policy review is approved by you, with Telegram's written answer where obtainable (ADR-0012) | Production Telegram adapter (Phase 03), any real-account use |
| G-3 Technical feasibility | Spikes S-01..S-06 pass their exit criteria | Phase 01 baseline pinning |
| G-4 Baseline | Versions pinned, ADRs moved from Proposed to Accepted | Phase 01 start |

Spikes are throwaway prototypes in a separate `spikes/` directory (not production code) with a written report each. They do not weaken G-2: the Telegram spikes run on test data centers only.

## 2. Platform order per phase (LD-08)

Every phase is developed and verified on **Windows 11 first**, then validated on **Android** before the phase closes. **Linux, macOS and iOS** are validated through CI portability builds and tests at the end of Phase 01, 05 and 08, and fully in Phase 08. Windows-only code is allowed only in platform shims behind a trait, never in domain or application crates (NFR-PORT-01).

## 3. Phase 00: Feasibility, compliance and architecture validation

**Status after Step 3 (evidence in `docs/evidence/step4/`):** S-03 Windows passed offline (TDLib v1.8.71 built, loaded, version and commit verified, no network). S-05a done. S-05b Windows partial (SQLCipher builds and behaves, not production-validated). S-01 and S-02 not started. S-04, S-06, S-07, S-08 not started. The compliance gate stays closed.

| Spike | Objective | Exit criteria | Depends on |
|---|---|---|---|
| S-01 Baseline | Create a throwaway Flutter + Rust hello-world on Windows and Android. Record `flutter doctor`, builds, exact versions. | Both builds run. Version list recorded. | G-1 |
| S-02 FRB boundary | Command, query and event stream. A Rust core that starts without Flutter. A core that survives engine detach on Android. | Calls round-trip. Stream delivers 10,000 events in order. The core keeps a counter alive with no UI. | S-01 |
| S-03 TDLib build (**Windows done**, Android and others pending) | Build `tdjson` from a pinned commit for Windows. Android through CI. Load it dynamically from Rust and call `getOption("version")`. | A Rust test loads the library and prints the version on both platforms. Build is reproducible from scripts. | G-1 |
| S-04 Telegram transport | **Preparation done, execution not approved.** On **test DCs only** (no personal account, no production sessions, no personal data; see telegram-test-credentials.md): authentication state machine, create a private channel, upload and download a 100 MB and a 1 GB file, `getChatHistory` paging, marker search, delete detection, restart mid-upload, FLOOD_WAIT behavior, runtime file-size limit discovery. | Each scenario has a recorded result. Answers to AS-02 and AS-03. Disk-use measurement for encrypted upload (F-13). | S-03, G-1, `api_id` (AQ-13) |
| S-05a SQLite access (rusqlite vs sqlx), plain SQLite | Compare build, footprint, FTS5, performance, Android cross-compile. | **Done** (no installation). Evidence: `docs/evidence/step3/s05a-sqlite-access-results.md`. | – |
| S-05b SQLite protection | Compare SQLCipher CE, OS-level only and field-level (report only) with the access library you choose. Build, performance, migration, backup, recovery, licensing, maintenance (criteria in ADR-0006). Benchmarks at 10K, 100K, 500K rows. | A filled-in comparison with measured numbers on Windows and Android. | Needs I-03, I-04 (OpenSSL), and your ADR-0005 decision |
| S-06 Android shims | Android Keystore access from Rust through JNI. Foreground-service and user-initiated transfer job hosting a headless core. | A key is stored and read after process restart. A headless core continues work with the Activity gone. | S-02 |
| S-07 Compliance | Execute the process in ADR-0012. Questions are **prepared, not sent** (AQ-12). Sending needs your approval of the text and a destination. Record answers. | Written assessment signed off by you. | A verified official route (none found yet) |
| S-08 iOS real-device background test | Tests iOS-1 to iOS-7 in ADR-0011 on a physical iPhone and test-DC account. Separate from CI. | Recorded results. No assumption that URLSession background transfers apply to MTProto. | S-03 for iOS (CI build), an Apple developer account, a physical iPhone |

**Phase 00 deliverables** (spec): ADRs, compatibility report (this matrix after spikes), TDLib integration prototype, compliance assessment, risk register, approved baseline.

**Exit gate**: spec says no production Telegram adapter until policy and technical feasibility are resolved. Spikes S-04 and S-07 together answer that.

## 4. Phase 01: Core foundation

**Progress is tracked by milestone (M1 to M6) in [phase-01-status.md](phase-01-status.md).**

**Baselines approved for Phase 01:** `rusqlite` behind repository interfaces (ADR-0005). Plain bundled SQLite, with a no-op database-key hook until SQLCipher is approved (ADR-0006). TDLib pinned to v1.8.71 (Windows build recorded). **Phase 01 has not started** and waits for your approval.

Scope: Rust workspace, Flutter shell, domain entities (including the Δ fields), provider interfaces, SQLite with migration runner, error model, logging with redaction, security foundation (key types, envelope format, secret wrapper), test infrastructure, CI.

**AQ-07 (approved)**: encryption is not on by default and not required in the MVP flow, but the schema includes `plaintext_hash`, `payload_hash`, `encryption_mode`, `key_id`, `intent_marker`, `layout`, the `conflicts` table, and `key_bundle_meta` from the first migration. Encryption features come later, but their columns do not need a user-data migration.

Acceptance (spec) plus:
- App starts on Windows and Android. The database survives restart.
- Provider-independent domain tests pass. The dependency lint (INV-01) is green.
- The core runs headless (INV-28).
- Benchmark harness exists and generates 1K, 10K, 100K, 500K synthetic rows.

Invariants verified: see [invariants.md coverage matrix](../00-governance/invariants.md).

## 5. Phase 02: Local Disk provider

Scope per spec. Additional requirements: streaming SHA-256 with a bounded buffer. Atomic copy. Crash tests at each step. Platform shims for Android SAF and scoped storage behind a trait.

Acceptance: spec criteria, plus a 10 GB file processed with measured memory below a documented cap, and fault-injection runs of the import and delete flows without catalog corruption.

## 6. Phase 03: Telegram provider (conditional)

**Starts only after G-2.** Scope per spec, implemented in `pcs-infra-telegram` behind a Cargo feature and a runtime flag (INV-29). Includes marker-based reconciliation, FLOOD_WAIT handling, expired reference re-resolution and runtime limit discovery (LD-09, INV-27).

Acceptance per spec, plus: kill-the-process tests at each step of upload, with no duplicate or orphan after reconciliation, using test DCs.

## 7. Phase 04: Virtual filesystem

Scope per spec. Adds `FileEntry` logical references, favorites, collections, tags and the conflict model. **AQ-08 (approved)**: a minimal, versioned manifest export is built here (ADR-0009): plaintext export with a warning, verify-only import, restore into an empty installation. It must be independently testable and **must not depend on Telegram**. CI runs its tests with the `telegram` feature off. Encryption of the manifest, remote copies, rolling backups and key bundles arrive in Phase 07.

## 8. Phase 05: File explorer UI

Scope per spec. The UI consumes the core through paginated queries and the event stream only. Windows first, then Android layouts. Linux, macOS and iOS get smoke-test builds.

## 9. Phase 06: Cache and preview

Scope per spec. Encrypted objects get locally generated previews only (AQ-10). Preview decoders run in bounded worker pools and are isolated from the UI.

## 10. Phase 07: Security and recovery

Scope per spec: key storage, key recovery (ADR-0010), manifest import and export (ADR-0009), remote encrypted manifest option, database backup, integrity verification, diagnostics.

Acceptance per spec, plus a fresh-install recovery test from each of: local manifest plus recovery key, remote manifest plus recovery key, and the no-manifest salvage path with an explicit statement of what is lost.

## 11. Phase 08: Production hardening

Scope per spec, plus full-platform regression on Linux, macOS and iOS (portability validation). Release-readiness review includes the compliance re-check: re-read the Telegram API Terms and confirm nothing has changed since G-2.

## 12. Deferred Phase 09: OS integration

Unchanged. WinFsp, File Provider, FUSE, DocumentsProvider. Not started before the standalone manager is shipped.

## 13. Per-phase protocol (spec §23 Step 4)

1. Define acceptance criteria and write them into the phase file under `docs/03-implementation/phases/`.
2. Identify dependencies.
3. Implement in small, tested commits.
4. Run unit, integration and regression tests.
5. Review the invariant coverage matrix.
6. Record evidence (command output, test report, benchmark JSON) under `docs/evidence/phase-NN/`.
7. Update the documentation and ADR statuses.
8. Commit. Write the phase report in the format of spec §23 Step 6.

## 14. Dependency graph

```text
G-0 → G-1 → S-01 → S-02 → S-06
              │      └────→ S-05
              └→ S-03 → S-04 ─┐
G-0 → S-07 (compliance) ──────┴→ G-2 → Phase 03
S-01..S-06 pass → G-3 → G-4 → Phase 01 → 02 → (03) → 04 → 05 → 06 → 07 → 08
```

Phase 03 may slip behind Phases 04 to 06 without blocking them, because the Local Disk provider exercises the same provider contract. If G-2 is not granted, the product still ships with Local Disk plus any future providers (S3-compatible is the most likely first candidate).

## 15. Reporting

At the end of each spike and each phase I will provide: implemented functionality, changed files, tests executed and results, performance evidence, remaining defects, invariant coverage, known limitations, and readiness for the next step. I will stop and wait for your approval at each gate.
