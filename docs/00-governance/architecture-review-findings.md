# Architecture Review Findings

An independent review of the specification (Step 2). Each finding says whether it conflicts with a locked decision, needs a decision, or is only a risk.

## A. Conflicts and gaps in the specification

| ID | Finding | Evidence | Proposed resolution | Needs approval |
|---|---|---|---|---|
| F-01 | `StorageObject` contains `remote_chat_id`, `remote_message_id`, `remote_file_id`. These are Telegram concepts inside a domain entity. This conflicts with P-01, INV-01 and rule 3. | Spec §7 vs §2, §20, §21 | Opaque `provider_locator` in the domain. Telegram fields live in an adapter-owned table. ADR-0013 | AQ-02 |
| F-02 | `content_hash` is ambiguous once encryption exists. It could be the plaintext hash or the ciphertext hash. | Spec §7 vs §15 | `plaintext_hash` and `payload_hash`. ADR-0007 | AQ-01 |
| F-03 | `FileAsset` has no folder membership field. | Spec §7 | **Resolved by your decision:** `FileEntry` catalog nodes, not `folder_id` on the asset. ADR-0014 | AQ-04 (approved, modified) |
| F-04 | The spec requires "logical reference" and "physical content" copies. INV-03 and the `StorageObject.asset_id` foreign key make a storage object belong to one asset, so a reference copy has no obvious representation. | Spec §10, §20 | **Resolved:** a logical reference is a new `FileEntry` for the same asset. A physical copy is a new `FileAsset` with new `StorageObject`s and an entry. ADR-0014 | AQ-04 (approved, modified) |
| F-05 | `owner_id`, `account_id` and the `accounts` table are referenced but never defined. | Spec §7, §11 | `Owner` (local profile) and `Account` (provider identity). ADR-0014 | AQ-03 |
| F-06 | `Collection` and `Tag` have no fields. There is no conflict-state model, although the spec requires explicit conflict states. | Spec §7, §16 | Defined in data-model.md. `conflicts` table added. ADR-0014 | Part of AQ-03/04 |
| F-07 | The transfer state diagram lists `RETRY` as a state. It has no pause, suspend, cancel-in-progress, or unknown-outcome state. Crash recovery and mobile suspension cannot be expressed. | Spec §13 | Full machine in ADR-0011 | AQ-06 |
| F-08 | The spec lists `recovery_manifests` and `audit_events` tables, but the manifest format, key recovery format and conflict storage are unspecified. | Spec §11, §14 | ADR-0009, ADR-0010, `conflicts` table | Yes |
| F-09 | Encryption and previews conflict. The spec wants to use remote previews or partial downloads for thumbnails. Encrypted payloads have no remote preview. | Spec §14 vs §15 | Encrypted objects use locally generated previews, cached under the cache key. Remote previews are used only for unencrypted objects. | AQ-10 |
| F-10 | Encryption and Telegram metadata conflict. A filename, MIME type or caption sent to Telegram leaks metadata even when the payload is encrypted. | Spec §9 vs §15 | In encrypted mode the remote filename is an opaque token and the caption holds only an opaque marker. ADR-0013 | Part of AQ-10 |
| F-11 | The spec says the key must not live in Telegram messages "or unprotected metadata", and also wants key recovery that does not depend on Telegram. Storing a wrapped key bundle remotely is useful but exposes it to offline guessing if it is passphrase-wrapped. | Spec §15 | Key slots. The remote copy holds only the high-entropy recovery-key slot. ADR-0010 | AQ-09 |
| F-12 | TDLib keeps its own database and file cache. This creates a second cache next to the PCS L3 cache, and a second encrypted store with its own key. The spec treats TDLib storage only as something to "protect". | Spec §9, §14, §15 | TDLib is a transport. Downloads are verified, moved into the PCS cache, then deleted from TDLib. TDLib's database key is held in the OS keystore. ADR-0004 | No |
| F-13 | Encrypted uploads need a ciphertext file on disk, because TDLib uploads from a path. That temporarily doubles the disk use for large files. | Spec §8, §13 | Measure in spike S-04. `inputFileGenerated` is an alternative to evaluate. ADR-0004 | No |
| F-14 | The spec lists five platforms in the MVP scope but gives no validation order. The owner has now supplied one (LD-08). | Spec §3 | ADR-0015 | No (locked) |
| F-15 | An `api_id` can only be registered by logging in with a real Telegram phone number. That number receives official notices. | `obtaining_api_id` | Decide the registering identity. telegram-test-credentials.md | Yes |
| F-16 | No verified official route for binding API policy questions was found. | telegram-correspondence | Treat support answers as non-binding. | Yes |
| F-17 | `sqlx-sqlite` has no SQLCipher or backup support and caps `libsqlite3-sys` below 0.41. `rusqlite` and `sqlx` cannot coexist. | S-05a evidence | ADR-0005 comparison. No choice made. | Yes (AQ-05) |
| F-18 | Decrypted plaintext for previews creates a second exposure surface after encryption. | ADR-0017 | Temp registry, encrypted caches, cleanup. | Approved direction (AQ-10) |

## B. Critical architectural risks

| Rank | Risk | Why it is critical | Mitigation | Register |
|---|---|---|---|---|
| 1 | Telegram policy. A storage-only client may breach API Terms §1.3. Sponsored-message support (§3.3) may apply. Accounts using unofficial clients are "under observation". | Could end the Telegram provider, or ban user accounts. | Compliance gate. Telegram optional by design. Written clarification before production. | R-01, R-02, R-03 |
| 2 | Telegram is not a guaranteed backup. | Users may treat it as the only copy. | Never describe it as permanent. INV-11 and last-copy checks. Manifest and export. | R-04 |
| 3 | Encryption key loss means permanent data loss. | Irreversible. | Mandatory recovery-key confirmation before the first encrypted upload. ADR-0010 | R-07 |
| 4 | Uncertain upload outcome after a crash can create duplicates or orphans. | Violates INV-08 and INV-11. | Write-ahead intent, marker in caption, reconcile before retry. ADR-0011 | R-08 |
| 5 | TDLib native build on five platforms. No prebuilt Android or iOS binary is provided by the Rust wrapper crate. | May block Android, the second priority platform. | Own pinned build, per-platform CI. Spike S-03. | R-05 |
| 6 | Mobile background limits (Android 15 `dataSync` allows 6 h per 24 h. iOS is stricter [UNVERIFIED]). | Large transfers may not complete in the background. | Suspension is a first-class state. Resume is the normal path. ADR-0011 | R-09 |
| 7 | Catalog loss. The catalog exists only on the device. | All logical structure lost. | Manifest export, rolling backups, remote encrypted manifest option | R-06 |
| 8 | Schema migration after user data exists. | INV-13. | Fields for encryption and hashes in Phase 01. Golden-database migration tests. | R-11 |
| 9 | Flutter 3.47 and Visual Studio 2026: the doctor shows OK, but the plugin ecosystem on this combination is unproven. | Build breakage | Pinned baseline after Phase 00 S-01 | R-12 |
