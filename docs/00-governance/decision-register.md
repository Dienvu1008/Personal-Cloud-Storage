# Decision Register

Three categories, kept apart: **Approved** (locked), **Proposed** (needs your approval), **Deferred** (intentionally not decided or not built). Nothing moves between categories without your explicit approval. This revision records your Step 3 decisions (install review, ADR-0005, ADR-0014, ADR-0010, Telegram credentials).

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
| PD-09 | **Key derivation and wrapping scheme v1** (domain-separated labels, MK derived from recovery entropy) | [0010](../adr/0010-key-management-and-recovery.md) | **New. Needs your review** |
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

## 4. Open requests to you

1. Review the **key derivation and wrapping scheme v1** in ADR-0010, especially the choice to derive the master key from the recovery entropy so that the 24 words alone recover encrypted files on a clean installation.
2. Review the Windows TDLib build and the S-05b Windows SQLCipher results (reported with this step).
3. Report what you find on `my.telegram.org` and register the credentials when you are ready.
4. Say which platform builds of TDLib and OpenSSL you want next (Android needs a route outside the approved installs).
