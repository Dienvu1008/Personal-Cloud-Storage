# Requirements

Tags: **[L]** = locked (from the spec or your instructions). **[P]** = proposed, with its ADR.

## 1. Scope

In scope for the MVP: a standalone cross-platform file manager with a logical filesystem over Telegram and Local Disk providers. Platform priority: Windows 11, Android, Linux, macOS, iOS [L, LD-08].

Out of scope: web app, OS virtual drives, FUSE, File Provider, DocumentsProvider, NAS integration, AI classification, multi-user collaboration, cross-device metadata sync, full-content indexing, file chunking [L, LD-09/10/11].

## 2. Functional requirements

### 2.1 Catalog and virtual filesystem
| ID | Requirement | Tag |
|---|---|---|
| FR-CAT-01 | Every logical file has a stable `asset_id` that never changes through rename, move or provider changes. | L (INV-02) |
| FR-CAT-02 | Folders: create, rename, move, delete, with no cycles and unique sibling names. | L |
| FR-CAT-03 | Files: move, rename, copy, delete, restore, view properties. | L |
| FR-CAT-04 | Rename and move never trigger a content transfer. | L (INV-04/05) |
| FR-CAT-05 | Copy is explicit: **logical reference** (a new `FileEntry` for the same asset) or **physical content copy** (new asset and storage objects). The operation is never inferred. | L; model approved (AQ-04, ADR-0014) |
| FR-CAT-11 | One `FileAsset` can have several `FileEntry` nodes (multiple locations). `StorageObject` is independent of folders. | Approved (AQ-04) |
| FR-CAT-06 | Delete is explicit about scope: remove from catalog, remove one storage object, or remove every replica. | L (INV-10) |
| FR-CAT-07 | Collections (many-to-many with assets), including a system Favorites collection. | L; model P |
| FR-CAT-08 | Tags (many-to-many with assets). | L; model P |
| FR-CAT-09 | Trash with restore. Purge is a separate, confirmed action. | L |
| FR-CAT-10 | One asset can have multiple storage objects (Telegram, Local Disk, future). Storage availability is shown separately from logical availability. | L |

### 2.2 Providers
| ID | Requirement | Tag |
|---|---|---|
| FR-PRV-01 | A common provider contract with explicit capabilities. No assumed operations. | L (INV-16) |
| FR-PRV-02 | Local Disk provider: internal storage, user-selected directories, external storage where supported, permission handling, import, export, copy, move, delete, metadata, hashing, change detection. | L |
| FR-PRV-03 | Telegram provider: authentication, private channel select or create, upload, download, message-to-file mapping, remote metadata, remote deletion detection, progress, FLOOD_WAIT handling, expired reference re-resolution. **Production implementation is blocked by the compliance gate.** | L (LD-07) |
| FR-PRV-04 | Files above the provider's current, runtime-reported limit are rejected before transfer starts, with a clear error. Limits are never hardcoded. | L (LD-09) |
| FR-PRV-05 | Adding a provider must not change the domain crate. | L |

### 2.3 Transfers
| ID | Requirement | Tag |
|---|---|---|
| FR-TRF-01 | All uploads and downloads go through one transfer engine. | L |
| FR-TRF-02 | Queue with priority, configurable concurrency, retry with exponential backoff and jitter, cancel, pause and resume where supported. | L |
| FR-TRF-03 | An upload is not "available remotely" until verification succeeds. | L (INV-07) |
| FR-TRF-04 | The local original is preserved until the remote copy is verified. | L |
| FR-TRF-05 | Downloads write to a temporary file, verify, then atomically move into place. Partial files are never visible as complete. | L (INV-09) |
| FR-TRF-06 | The transfer engine survives process death. Every uncertain upload outcome is reconciled before any retry. | L (INV-08, LD-16); model approved (AQ-06) |
| FR-TRF-07 | On mobile, suspension is a normal state. Transfers resume without duplicating uploads. | P (ADR-0011) |

### 2.4 Cache
| ID | Requirement | Tag |
|---|---|---|
| FR-CCH-01 | Three levels: metadata, preview, content. | L |
| FR-CCH-02 | Size limit, LRU or equivalent eviction, pinning for offline access. | L |
| FR-CCH-03 | Eviction never deletes authoritative content and is never shown as deletion. | L (INV-06) |
| FR-CCH-04 | Preview generation is asynchronous and never blocks navigation. | L |

### 2.5 Search
| ID | Requirement | Tag |
|---|---|---|
| FR-SRC-01 | Metadata search by name, extension, MIME type, size range, dates, folder, tag, collection, provider, availability. | L |
| FR-SRC-02 | FTS5 for full-text metadata search. | L |

### 2.6 Security and recovery
| ID | Requirement | Tag |
|---|---|---|
| FR-SEC-01 | Credentials and keys live in the OS secure store. Never in logs, Git, or ordinary files. | L (INV-14) |
| FR-SEC-02 | Optional client-side encryption before upload (AES-256-GCM, per-file random key, Argon2id for passphrase keys, versioned envelope). **Off by default. Enabled per provider. Never silently enabled for existing or all files.** | L; AQ-09 approved (ADR-0010) |
| FR-SEC-05 | A recovery key is generated when encryption is enabled. Encryption cannot be used until the user confirms they stored it. Recovery counts as configured only after that confirmation. | Approved (AQ-09) |
| FR-SEC-06 | Previews of encrypted content are generated locally after decryption, with controlled temp files, protected caches and cleanup. | Approved (AQ-10, ADR-0017) |
| FR-SEC-03 | A user-controlled key recovery path that does not depend on Telegram or a PCS server. | L requirement; design P |
| FR-SEC-04 | Two hashes: `plaintext_hash` and `payload_hash`. | Approved (AQ-01, ADR-0007) |
| FR-REC-01 | A versioned, portable recovery manifest. Export, import, validation. A minimal version ships in Phase 04, independent of Telegram. | L requirement; Phase 04 approved (AQ-08); format P (ADR-0009) |
| FR-REC-02 | Recovery on a fresh install, with explicit statements of what cannot be recovered. | L |
| FR-REC-03 | Integrity verification with visible failures. | L |
| FR-REC-04 | Telegram is never presented as a guaranteed permanent backup. | L |

### 2.7 Synchronization
| ID | Requirement | Tag |
|---|---|---|
| FR-SYN-01 | Reconcile the local catalog with the remote provider state, with explicit conflict states. | L |
| FR-SYN-02 | Initial indexing is paginated, resumable, memory-bounded, and reports progress. Later indexing is incremental with periodic reconciliation. | L |
| FR-SYN-03 | Entities carry stable IDs, revisions, tombstones and idempotency keys. No cross-device sync is claimed. | L (INV-18) |

### 2.8 User interface
| ID | Requirement | Tag |
|---|---|---|
| FR-UI-01 | Desktop layout: sidebar, breadcrumb, search, grid/list/details, context menu, properties panel. Mobile: adaptive navigation. | L |
| FR-UI-02 | Virtualized rendering for large folders. | L |
| FR-UI-03 | Availability states: Cloud only, Cached, Available offline, Uploading, Downloading, Verification required, Missing remotely, Conflict, Failed. Cache is never confused with authoritative storage. | L |
| FR-UI-04 | The UI holds no authority over transfer state or data. | L (INV-17) |
| FR-UI-05 | The application states, in its description and intro, that it uses the Telegram API (API Terms §2.2). | L if Telegram ships |

## 3. Non-functional requirements

| ID | Requirement | Target | Tag |
|---|---|---|---|
| NFR-PERF-01 | Open an indexed folder | < 200 ms | L (to be validated) |
| NFR-PERF-02 | Local metadata search | < 500 ms | L |
| NFR-PERF-03 | First visible page | < 200 ms | L |
| NFR-PERF-04 | Cached thumbnail load | < 100 ms | L |
| NFR-PERF-05 | 100,000-file catalog supported. 500,000 as stress. | benchmark | L |
| NFR-PERF-06 | No blocking network operation on the UI thread | always | L |
| NFR-MEM-01 | Large files are streamed. No unbounded buffering. | always | L |
| NFR-REL-01 | A crash at any point leaves the catalog consistent and transfers reconcilable. | always | L |
| NFR-REL-02 | Migrations preserve user data. | always | L (INV-13) |
| NFR-OBS-01 | All external operations emit structured, redacted traces. | always | L |
| NFR-PORT-01 | The domain and application crates compile with no platform-specific dependencies. | always | L (LD-08) |
| NFR-LIC-01 | Licenses of all dependencies are tracked and compatible with commercial distribution. | always | P |

## 4. Constraints

1. Telegram API Terms constrain the Telegram provider. See the compliance assessment.
2. Telegram file size limits are read at runtime. Statements of "2 GB" or "4 GB" in this documentation are informational only.
3. TDLib API changes between minor versions. The JSON interface is semver-stable per major version only.
4. iOS and Android restrict background execution. Desktop capabilities cannot be assumed.

## 5. Assumptions (to be confirmed)

| ID | Assumption | Confirm in |
|---|---|---|
| AS-01 | A private channel owned by the user is acceptable as a storage container under Telegram policy. | Compliance gate |
| AS-02 | TDLib can resume an interrupted upload after a process restart. | Spike S-04 |
| AS-03 | `searchChatMessages` over captions can find a PCS marker in a private channel reliably enough for reconciliation. | Spike S-04 |
| AS-04 | SQLCipher builds on Windows and Android with FTS5 and acceptable overhead. Windows needs OpenSSL, absent now (S-05a evidence). | Spike S-05b |
| AS-05 | flutter_rust_bridge works with Flutter 3.47.2 on Windows and Android with a core that outlives the UI. | Spike S-02 |

## 6. Traceability

| Principle | Requirements |
|---|---|
| P-01 | FR-PRV-01, FR-PRV-05, INV-01 |
| P-02 | FR-SRC-01, FR-UI-04, NFR-PERF-* |
| P-03 | FR-CAT-04, FR-CCH-03 |
| P-04 | FR-CAT-10, data-model Account/StorageObject |
| P-05 | FR-TRF-06, INV-17 |
| P-06 | FR-CAT-06, FR-TRF-04, INV-11 |
| P-07 | FR-REC-01..04 |
| P-08 | FR-TRF-07, NFR-PORT-01 |
