# Decision Register

Three categories, kept apart: **Approved** (locked), **Proposed** (needs your approval), **Deferred** (intentionally not decided or not built). Nothing moves between categories without your explicit approval. This revision records your Step 2 review.

## 1. Approved decisions (locked)

### 1.1 From the specification and earlier instructions

| ID | Decision | Source |
|---|---|---|
| LD-01 | Product principles P-01..P-08 | Spec §2 |
| LD-02 | Local-first modular monolith. Rust core. Flutter UI. No microservices or premature distributed architecture. | Spec header, §5, §6; review item 6 |
| LD-03 | TDLib for Telegram. No hand-written MTProto. | Spec §9 |
| LD-04 | MVP providers: Telegram (TDLib) and Local Disk. Telegram is a provider, not the foundation. | Spec §1, §4 |
| LD-05 | The application database owns the logical filesystem. No topic-per-folder mapping. | Spec §9, §10 |
| LD-06 | Invariants INV-01..20 and engineering rules 1..15 | Spec §20, §21 |
| LD-07 | Telegram compliance gate: no production Telegram adapter until policy feasibility is sufficiently established | Spec §4; Step 2 item 6; review additional requirement 1 |
| LD-08 | Platform priority: Windows 11, Android, Linux, macOS, iOS. Cross-platform from the start. No Windows-specific dependencies in domain or application core. | Step 2 item 4 |
| LD-09 | No file chunking in the MVP. Reject files above the provider's actual limit with a clear error. Keep the architecture extensible. | Step 2 item 5C |
| LD-10 | Out of scope: AI, cross-device sync (without a specified transport), OS virtual drives, web, multi-user | Spec §3, §23 |
| LD-11 | SQLite is the local catalog. FTS5 for metadata search. No full-content indexing. | Spec §11 |
| LD-12 | SHA-256, AES-256-GCM, Argon2id | Spec §5, §15 |
| LD-13 | No installation without approval. No real Telegram authentication until approved. Secrets, credentials and sessions never in Git or logs. | Steps 2 and 3 instructions |
| LD-14 | Phase-by-phase execution with evidence-based completion | Spec §23 |

### 1.2 Approved in your Step 2 review

| ID | Approval | Condition or modification | Documented in |
|---|---|---|---|
| AQ-01 | `plaintext_hash` and `payload_hash` replace `content_hash` | – | ADR-0007, data-model |
| AQ-02 | Telegram identifiers move to an adapter-owned mapping table. The domain stays provider-independent. | Review requirement 5: all provider-specific identifiers stay outside the domain | ADR-0013, data-model §3.7 |
| AQ-03 | Separate PCS data ownership (`Owner`) from provider accounts (`Account`), with explicit relationships and lifecycle | Lifecycle must be explicit | ADR-0014 §4, data-model §3.1 to 3.3 |
| AQ-04 | Catalog-node entity instead of `folder_id` on `FileAsset` | **Modified**: `FileEntry`. Multiple entries per asset. `StorageObject` independent of folders. | ADR-0014, data-model §3.5 to 3.7 |
| AQ-06 | Expanded transfer state model | **Condition**: no single oversized enum. Separate lifecycle, execution, retry classification and recovery/reconciliation state | ADR-0011, data-model §3.11 |
| AQ-07 | Encryption and hash schema foundations in Phase 01, with encryption not on by default | – | implementation-plan Phase 01, data-model |
| AQ-08 | Minimal versioned recovery manifest export in Phase 04 | Must be independently testable and independent of Telegram | ADR-0009, implementation-plan Phase 04 |
| AQ-09 | User-controlled recovery key when encryption is enabled | **Modified**: explicit confirmation that the key is stored before recovery counts as configured. No silent enablement for all files. No assumption of backup. | ADR-0010 |
| AQ-10 | Previews generated locally after decryption | Define secure temp-file handling, cache protection, metadata leakage and cleanup | ADR-0017 |
| AQ-12 | Telegram questions: **preparation only** | Identify a verified official route. Do not send until you approve the final message and destination. Do not assume ordinary support can bind API policy. | telegram-correspondence/ |
| AQ-13 | Test-server login spike: **preparation only, with limitations** | No personal account, production sessions or real personal data. Document credential acquisition and storage first. No credentials in Git or logs. | telegram-test-credentials.md |
| AQ-14 | CI for Linux, macOS, iOS where available | Separate CI validation from real-device validation. Test iOS TDLib background behavior separately. Do not assume URLSession background support applies to MTProto. | ADR-0015, ADR-0011 |

### 1.3 Additional requirements you stated (all locked)

| ID | Requirement | Where enforced |
|---|---|---|
| LD-15 | Telegram is never represented as guaranteed backup or permanent storage | FR-REC-04, UI copy rule, risk R-04 |
| LD-16 | Every uncertain upload outcome is reconcilable before retrying (no duplicate or orphaned remote objects) | ADR-0011 guard G-1, INV-32 |
| LD-17 | Never silently delete the last known valid copy | INV-11, delete planner |
| LD-18 | All provider-specific identifiers stay outside the domain model | INV-01, INV-24, ADR-0013 |
| LD-19 | No production features and no change to the approved architecture baseline during this review | Execution constraints |
| LD-20 | Do not modify existing Flutter, Rust, Android SDK/NDK, LLVM or Visual Studio installations unless a demonstrated compatibility issue requires it | Install review table |

## 2. Proposed decisions (awaiting your approval)

| ID | Proposal | ADR | Status of your review |
|---|---|---|---|
| PD-01 | ADR process | [0001](../adr/0001-record-architecture-decisions.md) | Not yet reviewed |
| PD-02 | Rust workspace layout and machine-checked dependency rule | [0002](../adr/0002-rust-workspace-and-dependency-rule.md) | Not yet reviewed |
| PD-03 | flutter_rust_bridge 2.13.0, core outlives the UI | [0003](../adr/0003-flutter-rust-bridge-boundary.md) | Not yet reviewed. Validated by S-02, S-06 |
| PD-04 | TDLib JSON interface with an in-house wrapper, built from pinned source | [0004](../adr/0004-tdlib-integration-and-native-build.md) | Not yet reviewed |
| PD-05 | **SQLite access layer: rusqlite vs sqlx. Comparison complete, no choice made.** | [0005](../adr/0005-sqlite-access-layer-and-migrations.md) | **Conditional (AQ-05). Comparison delivered, awaiting your decision** |
| PD-06 | **SQLite at-rest protection. Comparison only.** | [0006](../adr/0006-sqlite-at-rest-protection.md) | **Kept Proposed. S-05a done. S-05b needs installs.** |
| PD-07 | Large-file policy (implements LD-09) | [0008](../adr/0008-large-file-policy.md) | Not yet reviewed |
| PD-08 | Recovery manifest format | [0009](../adr/0009-recovery-manifest.md) | Direction approved (AQ-08). Format details still proposed |
| PD-09 | Key hierarchy and slots | [0010](../adr/0010-key-management-and-recovery.md) | Direction approved (AQ-09). Details still proposed |
| PD-10 | Transfer state model details, mobile execution | [0011](../adr/0011-transfer-state-machine-and-background-execution.md) | Direction approved (AQ-06). Details still proposed |
| PD-11 | Compliance gate procedure | [0012](../adr/0012-telegram-compliance-gate.md) | Not yet reviewed |
| PD-12 | Telegram storage layout details | [0013](../adr/0013-telegram-storage-layout-and-remote-mapping.md) | Direction approved (AQ-02, AQ-10). Details proposed |
| PD-13 | FileEntry model details, collection and tag attachment | [0014](../adr/0014-identity-collections-tags-conflicts.md) | Direction approved (AQ-03, AQ-04). Open questions listed |
| PD-14 | Platform priority execution and validation levels | [0015](../adr/0015-platform-priority-and-ci.md) | Direction approved (AQ-14) |
| PD-15 | Reconciliation and sync-readiness fields | [0016](../adr/0016-reconciliation-and-sync-readiness.md) | Not yet reviewed |
| PD-16 | Local preview and temporary-file handling | [0017](../adr/0017-local-preview-and-temporary-file-handling.md) | Direction approved (AQ-10). Details proposed |
| PD-17 | New proposed invariants INV-21..33 | [invariants.md](invariants.md) | Not yet reviewed |
| PD-18 | New proposed engineering rules 16..30 | [engineering-rules.md](engineering-rules.md) | Not yet reviewed |

## 3. Deferred items

| ID | Item | Reason | Revisit |
|---|---|---|---|
| DF-01 | **Installation of anything** (AQ-11) | You have not approved any item. The review table is delivered. | After your item-by-item approval |
| DF-02 | **Sending Telegram questions** (AQ-12) | Needs your review of the final message and approval of the destination. No verified official route for binding API policy answers was found. | After you approve the message and route |
| DF-03 | **Telegram test-server login spike** (AQ-13) | Needs a registered `api_id` and your decision on whose number registers it. Documented, not executed. | After credentials are available and the toolchain is approved |
| DF-04 | S-05b SQLCipher measurements | Needs OpenSSL (I-03/I-04) | After approval of the installs |
| DF-05 | rusqlite or sqlx choice | Awaiting your decision | After you review ADR-0005 |
| DF-06 | SQLCipher vs OS-level protection choice | Awaiting S-05b | After S-05b |
| DF-07 | Favorites and collections on assets vs entries | Open question in ADR-0014 | Your answer |
| DF-08 | Recovery key encoding (Base32 groups vs BIP-39 words) | Open question in ADR-0010 | Your answer |
| DF-09 | Chunked or multipart storage | LD-09 | After the MVP |
| DF-10 | Cross-device metadata sync | LD-10, INV-18 | Needs its own specification |
| DF-11 | OS integration (WinFsp, File Provider, FUSE, DocumentsProvider) | Phase 09 | After the standalone manager |
| DF-12 | Merge import of manifests | Sync problem | With DF-10 |
| DF-13 | Vault lock and inactivity wipe of temp plaintext | Not in the spec | After Phase 06 |
| DF-14 | Decoder process isolation | Phase 08 hardening | Phase 08 |
| DF-15 | Real-device iOS validation | Needs a physical iPhone and Apple developer account | When iOS work starts |

## 4. Current open requests to you

1. Review the install table and approve items individually: [install-review-I01-I06.md](../02-architecture/install-review-I01-I06.md).
2. Decide ADR-0005: `rusqlite`, `sqlx`, or "port, decide at Phase 01".
3. Review the Telegram contact-route finding and the draft message: [telegram-correspondence/](../04-security/telegram-correspondence/README.md).
4. Review how to obtain and store test credentials, including whose phone number registers the `api_id`: [telegram-test-credentials.md](../04-security/telegram-test-credentials.md).
5. Answer the open questions in ADR-0014 (favorites and collections target) and ADR-0010 (recovery key encoding).
