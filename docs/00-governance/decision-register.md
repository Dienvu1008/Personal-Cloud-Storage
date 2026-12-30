# Decision Register

Three categories, kept apart: **Approved** (locked), **Proposed** (needs your approval), **Deferred** (intentionally not decided or not built). Nothing moves between categories without your explicit approval. This revision records your Step 4 decisions (key architecture KEK model, Android CI-first, Phase 01 approval, deferrals).

## 1. Approved decisions (locked)

### 1.1 From the specification and earlier instructions

| ID | Decision | Source |
|---|---|---|
| LD-01 | Product principles P-01..P-08 | Spec §2 |
| LD-02 | Local-first modular monolith. Rust core. Flutter UI. No microservices or premature distributed architecture. | Spec header, §5, §6 |
| LD-03 | TDLib for Telegram. No hand-written MTProto. | Spec §9 |
| LD-04 | MVP providers: Telegram (TDLib) and Local Disk. Telegram is a provider, not the foundation. | Spec §1, §4 |
| LD-05 | The application database owns the logical filesystem. No topic-per-folder mapping. | Spec §9, §10 |
| LD-06 | Invariants INV-01..20 and engineering rules 1..15 | Spec §20, §21 |
| LD-07 | Telegram compliance gate stays closed: no production Telegram adapter until policy feasibility is sufficiently established | Spec §4 and your instructions |
| LD-08 | Platform priority: Windows 11, Android, Linux, macOS, iOS. Cross-platform from the start. No Windows-specific dependencies in domain or application core. | Step 2 item 4 |
| LD-09 | No file chunking in the MVP. Reject files above the provider's actual limit. Keep the architecture extensible. | Step 2 item 5C |
| LD-10 | Out of scope: AI, cross-device sync (without a specified transport), OS virtual drives, web, multi-user | Spec §3, §23 |
| LD-11 | SQLite is the local catalog. FTS5 for metadata search. No full-content indexing. | Spec §11 |
| LD-12 | SHA-256, AES-256-GCM, Argon2id | Spec §5, §15 |
| LD-13 | No installation without approval. No real Telegram authentication until approved. Secrets, credentials and sessions never in Git or logs. | Earlier instructions |
| LD-14 | Phase-by-phase execution with evidence-based completion | Spec §23 |

### 1.2 Approved in your Step 2 review

| ID | Approval | Condition or modification | Documented in |
|---|---|---|---|
| AQ-01 | `plaintext_hash` and `payload_hash` replace `content_hash` | – | ADR-0007 |
| AQ-02 | Telegram identifiers in an adapter-owned mapping table | Domain stays provider-independent | ADR-0013 |
| AQ-03 | `Owner` separate from provider `Account`, explicit lifecycle | – | ADR-0014 §4 |
| AQ-04 | `FileEntry` catalog nodes instead of `folder_id` on `FileAsset` | `StorageObject` independent of folders | ADR-0014 |
| AQ-06 | Expanded transfer state model | Separate dimensions, no single oversized enum | ADR-0011 |
| AQ-07 | Encryption and hash schema foundations in Phase 01 | Encryption off by default | implementation-plan |
| AQ-08 | Minimal versioned manifest export in Phase 04 | Independent of Telegram | ADR-0009 |
| AQ-09 | User-controlled recovery key with explicit confirmation | No silent enablement | ADR-0010 |
| AQ-10 | Previews generated locally after decryption | Secure temp files, cache protection | ADR-0017 |
| AQ-14 | CI for Linux, macOS, iOS, distinct from device validation | iOS background tested separately | ADR-0015, ADR-0011 |

### 1.3 Approved in your Step 3 review (this revision)

| ID | Decision | Condition | Documented in |
|---|---|---|---|
| I-01 | **SKIP.** No permanent environment variables. | – | install-review-I01-I06.md |
| I-02 | **SKIP.** No change to global or user `PATH`. | – | install-review-I01-I06.md |
| I-03 | **APPROVED.** vcpkg under `D:\dev`, pinned to tag `2026.10.16`. | See installation constraints below | install-review-I01-I06.md |
| I-04 | **APPROVED.** Only `gperf 3.3`, `openssl 3.6.5`, `zlib 1.3.2` through that vcpkg. | No other packages | install-review-I01-I06.md |
| I-05 | **APPROVED.** TDLib **v1.8.71**, not master. Record the exact commit and build configuration. | – | native/tdlib/, install-review-I01-I06.md |
| I-06 | **SKIP.** No ARM 32-bit Rust target. | – | install-review-I01-I06.md |
| AQ-05 | **APPROVED: `rusqlite` is the Phase 01 baseline.** | The access layer stays behind repository interfaces. No `rusqlite` types in the domain, ports or application core. SQLCipher is **not** validated and must not be called production-ready until it passes the required tests. | ADR-0005 |
| AQ-13 | **Credential ownership decided.** A **dedicated phone number** is used for the PCS developer account, separate from your personal Telegram account. **You personally** register the API credentials and inspect `my.telegram.org` for a developer contact route. | I do not log in, request OTPs, handle credentials or create a production session. The technical test-server spike keeps being prepared. **No login starts until you give approved test credentials and explicitly authorize that test.** | telegram-test-credentials.md |
| ADR-0014 | **Asset-level relationships by default.** Favorites, collections and tags reference `FileAsset`. All `FileEntry` records of one asset share them. | Design stays extensible for optional entry-level metadata later. Entry-level tags and favorites are **not** implemented in the MVP. | ADR-0014 |
| ADR-0010 | **Recovery key format: BIP-39, 24 English words, from 256 bits of CSPRNG entropy.** | The mnemonic is never used directly as a file key. A documented, versioned derivation and wrapping scheme with domain separation is required. The user must explicitly confirm storage before encrypted uploads. Recovery is tested on a clean installation without the original local database. | ADR-0010 |

### 1.3a Approved in your Step 4 review

| ID | Decision | Condition or modification | Documented in |
|---|---|---|---|
| **P01** | **Phase 01 is approved.** Scope: Rust workspace and boundaries, Flutter shell, domain and repository interfaces, `rusqlite` in `pcs-infra-sqlite`, migrations, Local Disk provider, `FileAsset`/`FileEntry`/`StorageObject`/virtual filesystem, transfer engine foundation with Local Disk, errors, structured logging, diagnostics, security abstractions and crypto foundations, recovery manifest foundation, unit/integration/migration/recovery tests. | Do not silently expand scope. Report any architecture conflict, security issue, destructive operation or dependency needing approval. Maintain all invariants. | ADR-0018 |
| P01-D | **Explicitly deferred:** production Telegram adapter, Telegram login or real account, multi-device sync, virtual drive or OS Explorer integration, multipart uploads, AI, microservices or distributed infrastructure. | – | section 3 |
| K-1 | **ADR-0010 revised to a KEK model.** BIP-39 24 words from 256-bit entropy stays. The recovery key is a **KEK** derived with HKDF-SHA256 (versioned context, salt, domain separation). Each file gets an **independent random DEK** wrapped by the KEK with authenticated encryption and **enforced nonce uniqueness**. Wrapped-key and encryption metadata are stored with the recovery metadata. Key identifiers stay discoverable. Rotation does not re-encrypt content where the design permits. The mnemonic, seed and raw entropy are never used as file keys. | Clarify four recovery capabilities. Clean-install tests show exactly what is possible with and without a manifest. Tests for generation, wrapping, unwrapping, rotation, wrong mnemonic, corrupted metadata, clean-install recovery. **Encryption is not enabled by default for any file in Phase 01.** | ADR-0010 |
| A-1 | **Android: CI-first.** Do not install additional Android dependencies on the Windows machine yet. Prepare CI builds for TDLib Android ARM64, OpenSSL for Android, Rust Android target integration, with artifact and dependency checksums. Pin NDK, Rust target, TDLib commit, OpenSSL version and build configuration. | Distinguish a successful CI build from real-device validation. **Do not claim Android support validated until integration tests pass.** | native/android/, ADR-0015 |
| T-1 | Telegram compliance gate **stays CLOSED**. No production adapter, no personal account, no login, no real data. The test-server spike remains a separate explicit authorization. | – | LD-07, LD-21 |

### 1.3b Approved in your M1 review

| ID | Decision | Condition or modification | Documented in |
|---|---|---|---|
| M1 | Checkpoint `05c3d9f` accepted as a Phase 01 foundation checkpoint. Phase 01 remains incomplete | – | phase-01-status.md |
| C-1 | **Modified:** synchronous domain and short repository operations; asynchronous provider operations; orchestration owns cancellation, progress, checkpoints, retries, concurrency; no runtime in domain or ports; bounded worker execution allowed in the Local Disk adapter | Define the async contract and test strategy before M2 | provider-contract.md |
| C-4 | **Approved:** NFC for logical names, collisions reported as conflicts, never merged, case policy separate | Required test set | data-model.md §1a, m2-plan.md |
| C-5 | **Approved with conditions 1 to 10:** provider-managed `.pcs-trash/`, separate confirmed purge | PCS Trash is not a backup | local-disk-provider.md |
| M2 | **Conditionally approved.** Scope: Local Disk provider and its required integration with domain, ports and SQLite catalog | Starts after C-3 approval. Stop after M2 and report before M3 | m2-plan.md |

**Not approved at that point:** C-3, C-2, C-6, C-7, C-8, C-9.

### 1.3c Approved in your M2 design review

| ID | Decision | Conditions | Documented in |
|---|---|---|---|
| C-3 | `sha2 =0.11.3` and `unicode-normalization =0.1.26`, both `default-features = false`, declared centrally and pinned in `Cargo.lock` | Verify the resolved graph and Windows and Android arm64 builds. License policy must handle `(MIT OR Apache-2.0) AND Unicode-3.0` | dependency-list-c3.md §0 |
| C-3 | Remove `uuid` feature `v7` | Only if the domain does not generate ids (verified). Keep id generation outside the domain. Check `cargo tree -e features`. Do not remove a feature another package needs | dependency-list-c3.md §0 |
| C-3 | Remove the unused declarations `tracing`, `tracing-subscriber`, `hkdf`, `aes-gcm`, direct `getrandom` | Re-add only when their milestones are approved | dependency-list-c3.md §0 |
| C-3 | U-1 (`serde_json` in Local Disk) and U-2 (`tempfile` in three more crates' tests) | **NOT APPROVED.** Not applied. M2 works without them | dependency-list-c3.md §0a |
| DENY | `deny.toml`: allow MIT, Apache-2.0, BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0. Reject the rest. No automatic copyleft, no wildcards, exceptions only with documented approval, `private.ignore` only for `publish = false` crates. Bans and source checks proportionate. Duplicate versions reported, not silenced | The policy does not select a PCS product license | `deny.toml` |
| SEC | RustSec advisory database from `https://github.com/RustSec/advisory-db` only, under `D:\dev\security-data\`, process-scoped configuration, never committed, no ignored advisory without review | Record fetch date and commit | evidence step6 |
| O-1 | Case-insensitive default. Deterministic, locale-independent Unicode default case folding, pinned data version, not ASCII-only, not `to_lowercase` | Tests for ASCII, composed and decomposed forms, sharp S, Greek sigma, Turkish I, collisions. No overwrite or merge | data-model.md §1b |
| O-2 | Narrow `pcs-application::import` | Idempotent, explicit conflicts, ports only, no infrastructure or Flutter dependency, not a facade, never modifies source files | m2-plan.md |
| O-3 | No new files inside imported or user-managed folders (deferred) | Writes only in the managed root, staging and `.pcs-trash/` | local-disk-provider.md |
| O-4 | Pause and resume across restarts deferred | Streaming, cancellation before commit, atomic publication, temp cleanup, crash recovery, no blind retry, 4 GiB under 64 MiB | m2-plan.md |
| M2 | **Authorized** in seven sub-checkpoints | Each buildable and fully tested. No M3, encryption, Telegram or sync. Stop after M2 with a full evidence report | m2-plan.md |
| GIT | Dependent Git commands run sequentially. Commit-message preparation never runs in parallel with the commit | – | – |

**Vendored data (disclosed for your review, not a crate):** the official Unicode `CaseFolding-18.0.0.txt` (Unicode-3.0, an allowed license), pinned by SHA-256. It is the source of the O-1 case folding and avoids adding a case-folding crate.

### 1.3d Approved in your M2.5 design review

| ID | Decision | Conditions | Documented in |
|---|---|---|---|
| D-1 | Separate `DirectoryScan` port for Local Disk user-directory imports. No filesystem fields in `StorageProvider` | Opaque locators, raw path components, NFC only in the application, no absolute paths as identity, structured skip reasons, no link or reparse-point following, no traversal outside the root, bounded-memory enumeration, no sensitive absolute paths in messages | local-disk-provider.md §7, `pcs-ports::scan` |
| D-2 | Test-only crate `pcs-integration-tests` (`publish = false`) may depend on application, sqlite, localdisk and testkit. No infrastructure in `pcs-application`, not even as dev-dependencies | Narrow documented lint exception only | arch-lint R8 |
| D-3 | `find_object_by_locator(provider_id, locator)` on the configured provider instance | Unique index plus transaction semantics; on a uniqueness conflict, roll back, reload and reconcile; never a second mapping | data-model.md §3a, local-disk-provider.md §7 |
| D-4 | Fast rescan (default, metadata comparison, re-hash on change) and deep verification (re-hash all). Full re-hash on every rescan rejected | Matching metadata is not content verification; freshness separate from integrity; documented same-size limitation; initial import hashes fully; 4 GiB bounded memory applies | data-model.md §3b, local-disk-provider.md §7 |
| R-1 | Trash ids are collision-resistant operation ids, with creation time as separate metadata | No unapproved dependency | local-disk-provider.md §5.1 |
| R-2 | Trash namespace identity | Stable provider-owned root identity, or constrain to one root | local-disk-provider.md §5.1 (one root per instance, `root_id`, nested roots refused) |
| R-3 | T-1 stays deferred to M3 and is not counted as an M2 test | **Closed in M3.2** (DX-1) | m2.4a, m3.2 evidence |
| R-5 | Simulated cross-volume errors are reported as simulated, never as second-volume validation | – | m2.4 and m2.4a evidence |
| R-6 | The restore race is not an accepted limitation: restore must never overwrite, even if another process creates the target after the check. Corrective checkpoint M2.6a before M3 | Structured conflict, destination unchanged, source recoverable, consistent journal, deterministic race tests, real Windows verification. Platform API, `unsafe` or a new dependency only after presenting alternatives | m2.6a evidence |

### 1.4 Installation constraints (approved, apply to every install action)

1. Keep all approved dependencies under `D:\dev` where applicable.
2. Do not modify global or user `PATH`, or existing toolchain installations.
3. Do not upgrade Flutter, Rust, Android SDK/NDK, LLVM or Visual Studio.
4. Do not install additional packages without asking.
5. Record installation results, disk usage, versions and rollback instructions.
6. **Stop if the actual installation plan differs materially from the approved table.**

### 1.5 Additional requirements you stated (all locked)

| ID | Requirement |
|---|---|
| LD-15 | Telegram is never represented as guaranteed backup or permanent storage |
| LD-16 | Every uncertain upload outcome is reconciled before retrying |
| LD-17 | Never silently delete the last known valid copy |
| LD-18 | All provider-specific identifiers stay outside the domain model |
| LD-19 | No production features and no change to the approved architecture baseline during review |
| LD-20 | Do not modify existing Flutter, Rust, Android SDK/NDK, LLVM or Visual Studio installations |
| LD-21 | Keep the Telegram compliance gate closed: no production Telegram adapter, no personal Telegram login, no real user data |
| LD-22 | I never log in, request OTPs, handle credentials or create sessions on your behalf |

## 2. Proposed decisions (awaiting your approval)

| ID | Proposal | ADR | Status |
|---|---|---|---|
| PD-01 | ADR process | [0001](../adr/0001-record-architecture-decisions.md) | Not yet reviewed |
| PD-02 | Rust workspace layout and dependency rule (now also bans `rusqlite` outside `pcs-infra-sqlite`) | [0002](../adr/0002-rust-workspace-and-dependency-rule.md) | Not yet reviewed |
| PD-03 | flutter_rust_bridge 2.13.0, core outlives the UI | [0003](../adr/0003-flutter-rust-bridge-boundary.md) | Not yet reviewed |
| PD-04 | TDLib JSON interface, in-house wrapper, pinned source build (now pinned to v1.8.71) | [0004](../adr/0004-tdlib-integration-and-native-build.md) | Windows build validated, see evidence. Other platforms pending |
| PD-06 | SQLite at-rest protection (SQLCipher vs OS-level) | [0006](../adr/0006-sqlite-at-rest-protection.md) | **Not validated.** S-05b Windows results recorded separately. Android not tested |
| PD-07 | Large-file policy | [0008](../adr/0008-large-file-policy.md) | Not yet reviewed |
| PD-08 | Manifest format details | [0009](../adr/0009-recovery-manifest.md) | Direction approved |
| PD-09 | Key architecture details (KEK model approved in direction, implemented and tested in Phase 01) | [0010](../adr/0010-key-management-and-recovery.md) | Revised per your Step 4 instruction. Accepted on your approval |
| PD-19 | Phase 01 conventions and the nine open items C-1..C-9 (synchronous ports, BIP-39 wordlist source, crate list, Unicode normalization, local delete behavior, Android CI, Flutter template packages, SQLite connection model, passphrase slot and encrypted manifest) | [0018](../adr/0018-phase-01-implementation-conventions.md) | C-1 decided (modified), C-3 approved (§1.3c), C-4 approved, C-5 approved with conditions. C-2, C-6 to C-9 open |
| PD-20 | Phase 01 milestone plan M1 to M6 (your Step 5 instruction) and the source editing discipline | [phase-01-status.md](../03-implementation/phase-01-status.md) | M1 and M2 accepted (M2 closed with M2.6a). M3 implemented, awaiting review |
| PD-21 | M3 plan: application services and transfer engine, sub-checkpoints M3.0 to M3.6, tests, acceptance criteria and decisions E-1 to E-12 | [m3-plan.md](../03-implementation/m3-plan.md) | **Approved** with E-1 to E-12 as recommended. M3.0 to M3.6 done, [M3 report](../evidence/step7/m3-report.md) awaiting review |
| PD-22 | M3.6 recommendations: C-8 keep one SQLite writer and one reader (revisit when a measured p99 read wait exceeds 16 ms), K-5 keep the closure wrapper and close it | [m3.6](../evidence/step7/m3.6-headless-scale-contention.md) | **Recommended, awaiting your approval** |
| PD-10 | Transfer state model details | [0011](../adr/0011-transfer-state-machine-and-background-execution.md) | Direction approved |
| PD-11 | Compliance gate procedure | [0012](../adr/0012-telegram-compliance-gate.md) | Not yet reviewed |
| PD-12 | Telegram storage layout details | [0013](../adr/0013-telegram-storage-layout-and-remote-mapping.md) | Direction approved |
| PD-15 | Reconciliation and sync-readiness fields | [0016](../adr/0016-reconciliation-and-sync-readiness.md) | Not yet reviewed |
| PD-16 | Preview and temp-file handling details | [0017](../adr/0017-local-preview-and-temporary-file-handling.md) | Direction approved |
| PD-17 | Proposed invariants INV-21..33 | [invariants.md](invariants.md) | Not yet reviewed |
| PD-18 | Proposed engineering rules 16..30 | [engineering-rules.md](engineering-rules.md) | Not yet reviewed |

## 3. Deferred items

| ID | Item | Reason | Revisit |
|---|---|---|---|
| DF-02 | **Sending Telegram questions** | You are inspecting `my.telegram.org` for a contact route. Message and destination need your approval. | After your findings |
| DF-03 | **Test-server login spike execution** | Needs credentials you register and your explicit authorization. The technical preparation continues. | When you give credentials and authorize |
| DF-04 | S-05b on Android, and a final SQLCipher decision | Needs OpenSSL for Android (not part of the approved install). Windows result recorded separately. | After your review of the Windows results |
| DF-06 | SQLCipher vs OS-level protection choice | Not validated | After S-05b is complete |
| DF-09 | Chunked or multipart storage | LD-09 | After the MVP |
| DF-10 | Cross-device metadata sync | LD-10 | Own specification |
| DF-11 | OS integration | Phase 09 | After the standalone manager |
| DF-12 | Merge import of manifests | Sync problem | With DF-10 |
| DF-13 | Vault lock and inactivity wipe | Not in the spec | After Phase 06 |
| DF-14 | Decoder process isolation | Phase 08 | Phase 08 |
| DF-15 | Real-device iOS validation | Needs a physical iPhone and Apple developer account | When iOS work starts |
| DF-16 | Optional entry-level metadata (entry tags, entry favorites) | Approved as extensibility only. Not in the MVP. | After the MVP |
| DF-17 | Android TDLib and OpenSSL-for-Android builds | Needs a CI route or tools outside the approved install list | When you approve a route |
| DF-18 | Linux, macOS, iOS TDLib builds | CI only | Portability checkpoints |

Resolved since the last revision: DF-01 (installs, now decided item by item), DF-05 (`rusqlite` chosen), DF-07 (asset-level), DF-08 (BIP-39 24 words).

## 4. Open requests to you (see the Phase 01 report for the current list)

1. Review the **key derivation and wrapping scheme v1** in ADR-0010, especially the choice to derive the master key from the recovery entropy so that the 24 words alone recover encrypted files on a clean installation.
2. Review the Windows TDLib build and the S-05b Windows SQLCipher results (reported with this step).
3. Report what you find on `my.telegram.org` and register the credentials when you are ready.
4. Say which platform builds of TDLib and OpenSSL you want next (Android needs a route outside the approved installs).
