# ADR-0018: Phase 01 implementation conventions and open items C-1 to C-9

Status: Proposed, with your decisions of the M1 review recorded below. Items not listed there remain unapproved.

## 0. Decisions recorded (M1 review)

| Item | Your decision | Where it is implemented |
|---|---|---|
| **C-1** | **MODIFIED.** Not synchronous-only. Domain rules and state transitions stay synchronous and deterministic. Short SQLite repository operations may stay synchronous. Storage provider operations with potentially long-running I/O must support asynchronous execution. Transfer orchestration owns cancellation, progress, checkpointing, retries and concurrency. No Tokio or other runtime in domain or ports. The Local Disk adapter may use bounded worker execution for blocking I/O. Define the async contract and its testing strategy before M2, and avoid a premature runtime dependency | [provider-contract.md](../02-architecture/provider-contract.md) |
| **C-3 (update, M2 design review)** | **Partly approved:** `sha2 =0.11.3` and `unicode-normalization =0.1.26` (both without default features), removal of `uuid/v7`, removal of the unused declarations `tracing`, `tracing-subscriber`, `hkdf`, `aes-gcm`, `getrandom`, and the `deny.toml` policy. U-1 and U-2 not approved | [dependency-list-c3.md](../02-architecture/dependency-list-c3.md) §0 |
| **O-1 to O-4** | Approved as recorded in the decision register §1.3c | [m2-plan.md](../03-implementation/m2-plan.md) §3a |
| **C-3 (original state)** | **NOT APPROVED YET.** Present the exact list (name, version, purpose, owning crate, features, license, transitive impact, Windows and Android compatibility, essential or deferrable). Centralize workspace dependencies, commit `Cargo.lock`, keep `cargo-deny` checks, prefer fewer dependencies. No new external crate before approval | [dependency-list-c3.md](../02-architecture/dependency-list-c3.md) (awaiting approval) |
| **C-4** | **APPROVED.** NFC for logical names, on creation and rename. Never alter physical paths or names of imported files. Detect NFC collisions and report an explicit conflict. Never merge or overwrite colliding entries. Case policy separate from NFC. Tests for composed and decomposed forms, collisions, rename, import, lookup | data-model.md section 1a. Tests N-1..N-10 in [m2-plan.md](../03-implementation/m2-plan.md) |
| **C-5** | **APPROVED with conditions 1 to 10** (entry deletion never deletes shared content, logical and physical deletion separate, restore recovers logical state and physical object, confirmed purge, never silently delete the last valid copy, recoverable trash metadata, atomic same-volume rename, copy-and-verify across volumes, handle collisions, missing metadata, disk full and interruption, document the reserved namespace). PCS Trash is not a backup | [local-disk-provider.md](../02-architecture/local-disk-provider.md) sections 4 and 5. Tests T-1..T-16 |
| C-2, C-6, C-7, C-8, C-9 | No decision yet | – |
Locked decisions touched: LD-02, LD-06, LD-08, LD-21

## 1. Phase 01 scope (approved, not expanded)
Rust workspace and boundaries, Flutter shell, domain and repository interfaces, `rusqlite` in `pcs-infra-sqlite`, migrations, Local Disk provider, `FileAsset`/`FileEntry`/`StorageObject`/virtual filesystem, transfer engine foundation with Local Disk, errors, structured logging, diagnostics, security abstractions and crypto foundations, recovery manifest foundation, and unit/integration/migration/recovery tests. Delivered in milestones M1 to M6 ([phase-01-status.md](../03-implementation/phase-01-status.md)).

Not in Phase 01: Telegram adapter or login, collections and tags (Phase 04), sync, virtual drives, chunking, AI, cache and previews (Phase 06), and anything in section 3 marked deferred.

## 2. Conventions in use
| Topic | Convention |
|---|---|
| Workspace | `crates/pcs-domain`, `pcs-ports`, `pcs-application`, `pcs-infra-sqlite`, `pcs-infra-localdisk`, `pcs-infra-crypto`, `pcs-core-api`, `pcs-testkit`, `tools/arch-lint` |
| Toolchain | `rust-toolchain.toml` pins 1.98.0 |
| Boundaries | `arch-lint` rules R1 to R6, run as tests and as a binary |
| Unsafe | `#![forbid(unsafe_code)]` in every crate and at workspace lint level |
| Effects | Time, ids, randomness, failure injection and key storage are ports |
| Errors | One `thiserror` enum per boundary. No `rusqlite` type leaves `pcs-infra-sqlite` |
| Ids | UUIDv7 from an `IdGenerator` port |
| Line endings | `.gitattributes`: LF everywhere, CRLF for `.cmd`/`.bat` |
| Editing | Structured edits or full validated rewrites. Tool rewrites only by `cargo fmt` and `cargo clippy --fix`, with a snapshot and diff |

## 3. Review table for C-1 to C-9

Legend for "Blocks": the first milestone that cannot proceed without your decision.

### C-1 Synchronous ports in Phase 01

| | |
|---|---|
| **Exact question** | May the provider, repository and crypto ports be synchronous (`fn`, `Send + Sync`) during Phase 01, with the transfer engine running jobs on a bounded pool of OS threads, and Tokio introduced only at the Flutter boundary or when a provider needs async I/O? |
| **Proposed decision** | Yes. Keep ports synchronous now. Re-decide before the Telegram adapter (Phase 03), which is inherently asynchronous. |
| **Current state** | Ports in `pcs-ports` are already synchronous. No Tokio dependency exists. |
| **Alternatives** | (a) Async ports now with `async-trait` and Tokio. (b) Native `async fn` in traits (stable since Rust 1.75) with Tokio. (c) Sync ports now, async facade in `pcs-core-api` later (proposed). |
| **Architectural impact** | The spec names Tokio as the async runtime. This proposal defers it and does not remove it. Converting synchronous ports to async later touches every port, its implementations and the engine, a mechanical but wide change. Telegram (TDLib) is event-driven, so an async or callback-based port will be needed by Phase 03. |
| **Security and recovery impact** | None directly. Synchronous code makes failpoint crash tests simpler and more deterministic, which helps INV-08 and INV-23 testing. |
| **Performance and build** | Blocking SQLite and file I/O gain nothing from async. Thread-per-job needs a bound (rule 6). Avoids Tokio and its dependencies in the build until needed. |
| **Blocks** | **M2** (the Local Disk provider implements the provider port) |

### C-2 BIP-39 English wordlist source

| | |
|---|---|
| **Exact question** | Where does the 2048-word BIP-39 English wordlist come from? |
| **Proposed decision** | Vendor the official `english.txt` from the `bitcoin/bips` repository at a pinned commit, embedded with `include_str!` and verified by a SHA-256 test, and write the small encoder ourselves. Do not add the `bip39` crate. |
| **Current state** | Nothing implemented yet (`pcs-infra-crypto` is a stub). |
| **Alternatives** | (a) The `bip39` crate 3.0.0 (rust-bitcoin): maintained and tested, but pulls extra dependencies and BIP-39 seed code PCS must not use. (b) Vendor the wordlist (proposed). (c) Another wordlist or encoding: rejected by your decision. |
| **Architectural impact** | Self-contained in `pcs-infra-crypto`. The encoder is short: 256 bits plus an 8-bit SHA-256 checksum, split into 11-bit indices. |
| **Security and recovery impact** | Critical for recovery: a wrong wordlist makes phrases unrecoverable. Mitigated by the pinned SHA-256 of the file, official test vectors for 256-bit entropy, and our own cross-platform known-answer tests. The vendored file's license terms must be checked before vendoring [UNVERIFIED]. |
| **Performance and build** | Negligible (about 13 KB of text). |
| **Blocks** | **M4** |

### C-3 Rust crate dependencies

| | |
|---|---|
| **Exact question** | Do you approve the crates declared at exact versions in the workspace `Cargo.toml`? |
| **Proposed decision** | Approve the list below. Each crate is compiled only when a milestone uses it, and each new edge into a protected crate needs an `arch-lint` allowlist change that is visible in review. |
| **Current state** | **Compiled now:** `uuid 1.29.3`, `serde 1.0.230`, `thiserror 2.0.21`, `zeroize 1.9.2`, `rusqlite 0.44.0` (approved, with `libsqlite3-sys`), `serde_json 1.0.157`, `tempfile 3.27.0` (tests only). **Declared, not compiled:** `sha2 0.11.3`, `hkdf 0.13.0`, `aes-gcm 0.11.1`, `getrandom 0.4.4`, `tracing 0.1.45`, `tracing-subscriber 0.3.24`. |
| **Alternatives** | Approve per milestone instead of as a list. Or replace individual crates: `ring` instead of the RustCrypto crates (larger C and assembly build, harder on Android), or `log` instead of `tracing` (spec names structured tracing). |
| **Architectural impact** | All are pure Rust except `rusqlite`'s bundled C SQLite. Cryptography uses RustCrypto, which needs no OpenSSL. |
| **Security and recovery impact** | `aes-gcm`, `hkdf`, `sha2` and `getrandom` are the cryptographic base of ADR-0010. They are widely used, but I have not reviewed their audit history [UNVERIFIED]. `cargo-deny` (installed) should run advisories and licenses in CI (M6). |
| **Performance and build** | Pure Rust, so they cross-compile to Android without extra tooling. |
| **Blocks** | **M2** (`sha2` for hashing, `tracing` for logging) |

### C-4 Unicode normalization of names

| | |
|---|---|
| **Exact question** | Should names be normalized to Unicode NFC (and case-folded) before the uniqueness and sorting key `name_normalized` is computed? |
| **Proposed decision** | Yes. Add the `unicode-normalization` crate and use NFC plus lower-case for `name_normalized`, before any user data exists. Keep the display `name` exactly as entered. |
| **Current state** | `name_normalized = name.to_lowercase()` without NFC. |
| **Alternatives** | (a) Keep lower-casing only (today). (b) NFC plus lower-case (proposed). (c) NFKC plus full case folding: also merges compatibility characters (for example ligatures), which is more aggressive than file systems are. |
| **Architectural impact** | `name_normalized` is stored and backs unique indexes. **Changing the rule after data exists needs a migration that recomputes it, and can create duplicate siblings that must become conflicts.** Deciding before M2 avoids that. |
| **Security and recovery impact** | Without NFC, two visually identical names (composed and decomposed, as macOS writes NFD) can coexist in one folder. That confuses users and allows spoofing. Manifest import must apply the same rule. |
| **Performance and build** | Small pure-Rust crate. Negligible cost per name. |
| **Blocks** | **M2** (Local Disk imports real file names) |

### C-5 Local Disk delete behavior

| | |
|---|---|
| **Exact question** | When the user confirms deleting a physical copy held by the Local Disk provider, where does the file go? |
| **Proposed decision** | Move it into a provider-owned `.pcs-trash/` directory inside the provider root, with a manifest line recording the original locator and time. Permanent removal is a separate, explicitly confirmed purge. No OS recycle bin integration in Phase 01. |
| **Current state** | Not implemented (M2). |
| **Alternatives** | (a) Provider-owned trash (proposed). (b) OS recycle bin through the `trash` crate. Familiar to users, but behavior differs per platform, Android has no recycle bin, and restore through the OS cannot update the catalog. (c) Immediate delete. Rejected: irreversible (INV-11, INV-19). |
| **Architectural impact** | Restore is a provider operation the catalog can track. The trash folder must be excluded from listing and reconciliation. |
| **Security and recovery impact** | Reversible by default. Deleted content still occupies disk and stays readable in the trash until purged, which the UI must state. |
| **Performance and build** | A rename on the same volume, so constant time. No crate. |
| **Blocks** | **M2** |

### C-6 Android CI without a remote

| | |
|---|---|
| **Exact question** | How is the Android ARM64 CI build run, given that the repository has no Git remote and no CI runner? |
| **Proposed decision** | Write the pinned CI workflow and scripts in M6. Until a remote and runner exist, use a local `cargo ndk` arm64 build of the Rust crates as interim evidence, labelled "local cross-compile, not CI, not device-validated". Ask you for the CI provider and remote at M6. |
| **Current state** | Nothing written yet. |
| **Alternatives** | (a) Choose a CI provider now (for example GitHub Actions; needs a remote and your account). (b) Local Docker or WSL build (needs installs, which you deferred). (c) Defer all Android evidence to M6 (proposed). |
| **Architectural impact** | None. |
| **Security and recovery impact** | A remote holds the source. Its access control and secrets handling (none needed for builds) must be decided. |
| **Performance and build** | CI minutes for TDLib and OpenSSL builds can be long (TDLib alone took about 9 minutes locally for one target). |
| **Blocks** | **M6** (your Phase 01 acceptance criterion 2 cannot be met without it) |

### C-7 Flutter template packages

| | |
|---|---|
| **Exact question** | May `flutter create` add the template's default packages (`cupertino_icons`, `flutter_lints`) to the shell? |
| **Proposed decision** | Yes for `flutter_lints` (dev only). Remove `cupertino_icons` unless the shell uses it. Add nothing else until M5 needs it, including `flutter_rust_bridge`, which is pinned at 2.13.0 by ADR-0003. |
| **Current state** | No Flutter project exists. |
| **Alternatives** | Minimal `pubspec.yaml` written by hand without the template. |
| **Architectural impact** | None beyond the boundary in ADR-0003. |
| **Security and recovery impact** | Pub packages are supply chain. `pubspec.lock` is committed. |
| **Performance and build** | Negligible. |
| **Blocks** | **M5** |

### C-8 SQLite connection model

| | |
|---|---|
| **Exact question** | Is one writer connection plus one read-only connection (WAL) enough for Phase 01? |
| **Proposed decision** | Yes for now. Add a bounded reader pool only if M3 measurements show reads waiting on each other. |
| **Current state** | Implemented exactly so in `SqliteStore` (writer behind a mutex, one reader behind a mutex). |
| **Alternatives** | A pool of N read connections now. |
| **Architectural impact** | Hidden behind the `Store` port. Changing it touches only `pcs-infra-sqlite`. |
| **Security and recovery impact** | A single writer keeps the single-writer rule (INV-30) simple to prove. |
| **Performance and build** | Concurrent UI reads serialize on one connection. Measured listing latency in S-05 was well below 1 ms per page, so this is unlikely to matter at Phase 01 scale. |
| **M3.6 measurement** | Reader waits under engine load: p99 10.3 ms with 4 readers, 30.2 ms with 16 tight-loop readers. Threshold fixed before the run: 16 ms. **Recommendation: keep one writer and one reader, revisit when a measured p99 read wait exceeds 16 ms.** Awaiting your approval. See [m3.6](../evidence/step7/m3.6-headless-scale-contention.md) |`n| **Blocks** | Nothing. Revisit in M3 |

### C-9 Passphrase slot and encrypted manifest

| | |
|---|---|
| **Exact question** | Are the optional passphrase slot (Argon2id) and the encrypted recovery manifest deferred to Phase 07? |
| **Proposed decision** | Yes. M4 delivers the recovery-phrase KEK, random DEKs, wrapping, rotation chain, the nonce ledger, and a **plaintext** manifest with an explicit warning, plus clean-install recovery tests for all four capabilities in ADR-0010 section 6. |
| **Current state** | Schema for key generations, chain, nonce ledger and recovery state exists (migration 2). Nothing else is implemented. |
| **Alternatives** | (a) Encrypted manifest in M4. It needs a manifest DEK wrapped by the KEK, which is a small step once wrapping exists. (b) Passphrase slot in M4. Needs `argon2` and parameter calibration on Android. |
| **Architectural impact** | The manifest container already reserves the encryption flag (ADR-0009), so adding encryption later is not a format break. |
| **Security and recovery impact** | **A plaintext manifest exposes file names, folder structure and hashes** to anyone who reads the exported file. Until Phase 07 the export must carry a clear warning and never be uploaded to a provider. Option (a) removes that exposure earlier at low cost. **I would accept (a) if you prefer it.** |
| **Performance and build** | Option (b) adds `argon2` and roughly 64 MiB peak memory per unwrap. |
| **Blocks** | **M4** |

### Summary

| Item | Proposed / decided | Blocks |
|---|---|---|
| C-1 Execution model | **Decided (modified):** async provider contract, sync domain and repositories | M2 (contract defined) |
| C-2 BIP-39 wordlist | Proposed: vendor the official file, pinned by SHA-256 | M4 |
| C-3 Crate list | **Awaiting approval** of dependency-list-c3.md | M2 |
| C-4 Unicode normalization | **Approved:** NFC, case policy separate | M2 |
| C-5 Local delete | **Approved with conditions:** provider-owned `.pcs-trash/` with explicit purge | M2 |
| C-6 Android CI | Defer to M6, interim local cross-compile clearly labelled | M6 |
| C-7 Flutter template | `flutter_lints` only | M5 |
| C-8 Connection model | One writer plus one reader | – |
| C-9 Passphrase and encrypted manifest | Defer both, or move the encrypted manifest into M4 | M4 |
