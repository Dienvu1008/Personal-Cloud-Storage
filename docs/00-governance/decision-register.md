# Decision Register

Two categories are kept strictly apart. Nothing moves from Proposed to Locked without explicit owner approval.

## 1. Locked decisions

| ID | Decision | Source |
|---|---|---|
| LD-01 | Product principles P-01..P-08 (provider independence, local-first, content/metadata separation, explicit ownership, deterministic core, no silent data loss, recoverability, progressive platform support) | Spec §2 |
| LD-02 | Architecture: local-first modular monolith. Rust application core. Flutter/Dart UI. | Spec header, §5, §6 |
| LD-03 | Telegram is accessed through TDLib. MTProto is not hand-implemented. | Spec §9 |
| LD-04 | MVP providers are Telegram (TDLib) and Local Disk. Telegram is a provider, not the architectural foundation. | Spec §1, §4 |
| LD-05 | The application database owns the logical filesystem. There is no one-topic-per-folder mapping. | Spec §9, §10 |
| LD-06 | Mandatory invariants INV-01..20 and engineering rules 1..15 | Spec §20, §21 |
| LD-07 | Telegram compliance is a mandatory gate. No production Telegram adapter before the gate is reviewed and approved. | Spec §4, Phase 00; owner message, item 6 |
| LD-08 | Platform priority: (1) Windows 11, (2) Android, (3) Linux, (4) macOS, (5) iOS. The architecture stays cross-platform from the start. No Windows-specific dependencies in the domain or application core. | Owner message, item 4 |
| LD-09 | No file chunking in the MVP. Files above the selected provider's actual limit are rejected with a clear error. The architecture stays extensible for multipart storage. | Owner message, item 5C |
| LD-10 | Out of the initial architecture: AI features, cross-device sync (without a specified metadata transport), OS-level virtual drives, web app, multi-user collaboration | Spec §3, §23 Step 5 |
| LD-11 | SQLite is the local catalog. FTS5 is used for metadata search. Full-content indexing is excluded from the MVP. | Spec §11 |
| LD-12 | Algorithms named by the spec: SHA-256 for integrity, AES-256-GCM for content encryption, Argon2id for password-derived keys | Spec §5, §15 |
| LD-13 | Process constraints: no dependency installation without approval. No real Telegram authentication until approved. Secrets, API credentials and sessions are never committed. | Owner message, items 2, 3, 8 |
| LD-14 | Execution protocol: phase by phase, evidence-based completion, no completion claims from file existence alone | Spec §23 |

## 2. Proposed decisions (each has an ADR, all status `Proposed`)

| ID | Proposal | ADR | Recommendation | Locks when |
|---|---|---|---|---|
| PD-01 | ADR process and decision states | [0001](../adr/0001-record-architecture-decisions.md) | Adopt | Approved |
| PD-02 | Rust workspace layout and machine-checked dependency rule | [0002](../adr/0002-rust-workspace-and-dependency-rule.md) | Adopt | Approved |
| PD-03 | flutter_rust_bridge 2.x boundary. Core runs without Dart. | [0003](../adr/0003-flutter-rust-bridge-boundary.md) | Adopt, pin 2.13.0 | Phase 00 S-02 passes |
| PD-04 | TDLib via its JSON C interface and a thin in-house Rust wrapper. TDLib built from source and pinned. | [0004](../adr/0004-tdlib-integration-and-native-build.md) | Adopt | Phase 00 S-03/S-04 pass |
| PD-05 | rusqlite plus a single-writer DB thread. Versioned SQL migrations. | [0005](../adr/0005-sqlite-access-layer-and-migrations.md) | Adopt | Phase 00 S-05 passes |
| PD-06 | SQLite at-rest protection (SQLCipher vs OS-level vs field-level) | [0006](../adr/0006-sqlite-at-rest-protection.md) | Comparison only. Leaning SQLCipher CE. **Not locked.** | Phase 00 S-05 benchmark and your review |
| PD-07 | Hash model: `plaintext_hash` and `payload_hash` replace `content_hash` | [0007](../adr/0007-hash-model.md) | Adopt | Approved |
| PD-08 | Large-file policy (reject, no chunking) and reserved extension points | [0008](../adr/0008-large-file-policy.md) | Adopt (implements LD-09) | Approved |
| PD-09 | Versioned recovery manifest | [0009](../adr/0009-recovery-manifest.md) | Adopt | Phase 07 prototype and approval |
| PD-10 | Key hierarchy, key slots, recovery key | [0010](../adr/0010-key-management-and-recovery.md) | Adopt | Approved |
| PD-11 | Transfer state machine, mobile suspension and duplicate-upload prevention | [0011](../adr/0011-transfer-state-machine-and-background-execution.md) | Adopt | Approved |
| PD-12 | Telegram compliance gate procedure | [0012](../adr/0012-telegram-compliance-gate.md) | Adopt | Approved |
| PD-13 | Telegram storage layout and remote mapping kept out of the domain | [0013](../adr/0013-telegram-storage-layout-and-remote-mapping.md) | Adopt | Phase 00 S-04 passes |
| PD-14 | Owner/Account split, Collection, Tag, Conflict, folder placement and aliases | [0014](../adr/0014-identity-collections-tags-conflicts.md) | Adopt | Approved |
| PD-15 | Platform priority execution and CI strategy | [0015](../adr/0015-platform-priority-and-ci.md) | Adopt | Approved |
| PD-16 | Reconciliation model and sync-readiness fields | [0016](../adr/0016-reconciliation-and-sync-readiness.md) | Adopt | Approved |

## 3. Decisions requiring your approval

| ID | Question | Recommendation |
|---|---|---|
| AQ-01 | Replace the spec's `content_hash` with `plaintext_hash` and `payload_hash` (ADR-0007)? | Yes. The single field is ambiguous once encryption exists. |
| AQ-02 | Remove `remote_chat_id`, `remote_message_id`, `remote_file_id` from the domain `StorageObject` and store them in an adapter-owned table behind an opaque `provider_locator` (ADR-0013)? | Yes. The spec fields conflict with P-01, INV-01 and rule 3. |
| AQ-03 | Add `Owner` (local profile) as a separate entity from `Account` (provider identity)? The spec uses `owner_id` and `account_id` without defining either. | Yes (ADR-0014). |
| AQ-04 | Add `folder_id` to `FileAsset` and model "logical reference copy" as an `asset_alias` row? The spec has no folder membership field and requires two copy kinds. | Yes (ADR-0014). |
| AQ-05 | Use `rusqlite` instead of `sqlx` for the access layer? The spec allows "SQLx or equivalent". | Yes. `sqlx-sqlite` 0.9.1 has no SQLCipher feature. `rusqlite` 0.44 has `bundled-sqlcipher`. |
| AQ-06 | Make the transfer state machine richer than the spec's diagram (`PAUSED`, `SUSPENDED`, `OUTCOME_UNKNOWN`, `CANCELLING`, `CANCELLED`)? | Yes (ADR-0011). The spec's diagram cannot express crash recovery or mobile suspension. |
| AQ-07 | Move the schema fields for encryption and hashes into Phase 01, instead of waiting for Phase 07? | Yes. Adding them later means migrating user data. |
| AQ-08 | Move a basic local manifest export from Phase 07 to Phase 04, once the catalog holds user data? | Yes. Catalog loss is a real risk as soon as the catalog has user data. |
| AQ-09 | Key recovery: recovery key as the default slot, optional passphrase slot, passphrase slot never uploaded by default? | Yes (ADR-0010). |
| AQ-10 | Encryption and remote previews conflict. Encrypted objects cannot have Telegram-side thumbnails. Accept that encrypted files get locally generated previews only? | Yes. |
| AQ-11 | Approve the toolchain install plan in [platform-toolchain-matrix.md](../02-architecture/platform-toolchain-matrix.md)? | Yes, but only the items marked "Required for Phase 00". |
| AQ-12 | Send the questions in [telegram-compliance-assessment.md §8](../04-security/telegram-compliance-assessment.md) to Telegram, and by which channel? | Yes. The official contact channel for this kind of question is itself unresolved. |
| AQ-13 | Telegram test data centers with reserved test numbers (`99966XYYYY`) for the Phase 00 authentication spike. No real account is involved. Requires an `api_id`. | Yes. Real-account testing happens only after the compliance gate. |
| AQ-14 | Platform strategy for Linux, macOS and iOS: validated through CI runners and physical or borrowed devices, not this machine? | Yes. |
