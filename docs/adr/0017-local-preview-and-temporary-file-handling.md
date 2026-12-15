# ADR-0017: Local preview generation and temporary-file handling for decrypted content

Status: Proposed. Implements AQ-10 (approved): generate previews locally after decryption, with secure temporary-file handling, cache protection, metadata-leakage rules and cleanup.
Locked decisions touched: spec §14 (preview generation, protect cache when encryption is enabled), INV-06, INV-09, INV-14, INV-20

## Context
Encrypted objects have no provider-side previews. Previews and "open" operations therefore need plaintext on the local device for some time. That plaintext is the weakest point of an encryption feature: temp files, thumbnail caches, OS indexers and crash leftovers can leak what the envelope protects. Unencrypted objects have the same lifecycle questions for temp files, but a lower sensitivity.

## Decision

### 1. Where plaintext may exist
| Place | Allowed? | Rules |
|---|---|---|
| Process memory, streaming decrypt to a decoder | Preferred | Bounded buffers. Zeroize key material. Plaintext buffers for small files are dropped as soon as the preview is produced. |
| App-private temp directory (`<app-data>/tmp/plain`) | When a decoder or "open" needs a file path | Rules in section 2. |
| User-visible folders, Downloads, shared storage | Only on an explicit "Export" or "Save a copy" by the user | The UI states that the exported file is no longer protected by PCS. |
| OS thumbnail caches, search indexers, cloud-sync folders | **Never by PCS's own action** | The app-private directory is outside sync and indexed locations where the OS allows exclusion (see section 6). |
| Logs, crash reports, diagnostics bundles | Never | No content, no file names for encrypted objects, no thumbnails. |

### 2. Temporary plaintext files
1. Created only in the app-private `tmp/plain` directory, which sits under the app data root. Restrictive permissions: owner-only on Unix, a per-user ACL on Windows, the app sandbox on mobile.
2. Random, non-descriptive names (`<random-128-bit>.tmp`). No original file name, extension, or asset id in the path. The extension needed by a decoder is passed as a parameter or implied by the decoder, not encoded in the path, where the decoder allows it.
3. Created with exclusive-create semantics and written through a streaming decrypt (never the whole file in memory).
4. Registered in a `temp_files` table (path, purpose, created_at, owner job or preview id) **before** the file is created, so a crash leaves a record.
5. Deleted when the consumer finishes, when the user closes the viewer, on cancel, on error, and by a cleanup pass.
6. **Startup cleanup**: the whole `tmp/plain` directory is emptied at startup, and `temp_files` rows are reconciled.
7. **Lock and logout cleanup**: when the vault locks (when added), when an account or the encryption policy is removed, or when the user presses "Clear temporary files", everything in `tmp/plain` is removed.
8. Deletion is best effort. Overwriting before delete is not reliable on SSDs, copy-on-write filesystems or flash storage, so the design does not claim secure erasure. It reduces exposure time and removes references. The security documentation says this.
9. Size limits: a cap on total temp plaintext (default 2 GiB, configurable) with LRU removal of idle files. Large "open" requests ask for confirmation.
10. Disk-full handling: temp creation failure is a retryable error, not a data-loss risk (fault matrix #10).

### 3. "Open with external application"
Opening a decrypted file in another app requires the plaintext to leave the app's control. This is allowed only as an explicit user action:
- Show a one-time notice per session ("This opens a decrypted copy that other apps can read").
- Place the file in the temp directory, hand it to the OS, and watch for modification so edits can be offered back as a new version (new asset version, never an overwrite of an object).
- Remove it on app exit or after a timeout. On platforms where the file cannot be deleted while the other app holds it, retry at startup.
- On mobile, share through the platform's sandboxed mechanism with a temporary URI grant, not a world-readable path.

### 4. Preview and thumbnail cache protection
- L2 (preview) and L3 (content) cache entries for **encrypted** objects are never stored in plaintext. Thumbnails and previews are encrypted at rest with a **cache key** derived from the master key with HKDF (`info = "pcs-cache-v1"`), using the same segmented AEAD as payloads.
- L3 content for encrypted objects is stored as the verified **payload** (the envelope form). Decrypting happens on open, into memory or the temp area. This avoids plaintext at rest at the cost of CPU on each open. Alternative: store decrypted content in an encrypted cache container. Decide in Phase 06 with measurements (open latency for large files).
- Previews for unencrypted objects are stored normally, since the content is already unprotected at the provider. The user can opt in to encrypting the whole cache regardless (Phase 06 setting).
- Cache entry metadata (`cache_entries`) never contains names for encrypted objects; it references `asset_id`.
- The preview cache index lives in the catalog database, so it is protected exactly like the catalog (ADR-0006).
- Eviction removes cache files only and never touches authoritative storage (INV-06). A cache wipe is always safe.
- Pinned (offline) encrypted files stay in envelope form.

### 5. Metadata leakage rules
| Surface | Rule |
|---|---|
| Thumbnail contents | A thumbnail reveals content. It is protected as above and cleared with the cache. |
| EXIF and embedded metadata (GPS, device model, authors) | Previews are generated from decoded pixels, with metadata stripped, so the preview cache does not retain EXIF. The properties panel may display metadata read from the file when the user opens it, and it is not cached beyond the session unless the user pins it. |
| File names | In encrypted mode the provider sees an opaque name. Local file names live only in the catalog (protected) and in the manifest (encrypted). |
| Sizes and timing | Sizes (envelope-padded sizes are not hidden) and upload times are visible to the provider. This is documented as a known limitation, not hidden. |
| Hashes | `plaintext_hash` is never sent to the provider in encrypted mode (ADR-0007). |
| Logs | Never include decoded content, file names for encrypted objects, or thumbnail data. |
| OS-level traces | Recent-files lists, jump lists, preview handlers, Quick Look, Windows Explorer thumbnail cache and mobile media scanners can record names or thumbnails when a decrypted file is placed in a user-visible location. The app avoids user-visible locations, marks the directories as not-indexed where the OS allows, and documents what it cannot control. |
| Screenshots and task switchers | An option hides previews of encrypted content in the app switcher where the platform supports it (for example `FLAG_SECURE` on Android). Default decided in Phase 06. |

### 6. Decoder isolation
Files can be malformed or hostile. Decoders (images, video frames, PDF pages) are native code with a large attack surface.
- Run in a bounded worker pool, with a time limit, a memory limit, and a size limit on input and output.
- Prefer platform decoders and memory-safe libraries. Where a native decoder is needed, it runs behind the unified preview interface in `pcs-infra-preview`. Process isolation for decoders is deferred and listed as a hardening item for Phase 08.
- A decoder failure marks the preview `FAILED` for that asset version and shows a generic icon. It never blocks navigation (FR-CCH-04).

### 7. Cleanup behavior summary
| Trigger | Action |
|---|---|
| Viewer closed or job done | Delete that temp file |
| App start | Empty `tmp/plain`, reconcile `temp_files` |
| Crash or kill | Handled at next start |
| Encryption policy turned off | Keep existing encrypted objects readable. Offer to clear encrypted-cache entries. |
| Logout or account removal | Remove TDLib directories and cache entries created for that account's encrypted objects (previews stay only if derived from content still held locally and the user chooses to keep them) |
| User "Clear cache" | Remove L2/L3 files and temp files. Pinned items are removed only if the user confirms |
| Cache limit reached | LRU eviction of unpinned entries |

## Alternatives considered
| Option | Verdict |
|---|---|
| Decrypt to the normal cache directory and treat it like any cache | Leaves plaintext at rest. Rejected for encrypted objects. |
| Always keep previews in plaintext for speed | Rejected for encrypted objects. Thumbnails reveal content. |
| Use the OS temp directory (`%TEMP%`) | World-searchable, indexed, and cleaned unpredictably. Rejected. |
| In-memory only, never write plaintext | Not possible for decoders and external apps that need paths. Used wherever it is possible. |
| Secure-overwrite on delete | Unreliable on modern storage. Not claimed. |
| Per-decoder OS process sandbox now | Deferred to Phase 08 hardening. |

## Consequences
- Positive: no plaintext at rest in the cache for encrypted objects, a bounded exposure window for temp files, a clear user-facing boundary for exports.
- Negative: CPU cost on each open, more cache code, and a limit on what can be promised about OS-level traces and SSD erasure.
- Risk: R-26 (plaintext exposure through temp files and OS traces).

## Validation
- Tests: after a preview or open flow, no file with plaintext remains under app data outside the registered temp files. A canary string embedded in a test file is searched for across the data directory after the flow, after a crash, and after the startup cleanup.
- Fault injection: kill during decrypt-to-temp, then check the startup cleanup removes everything.
- Encrypted cache entries are not decodable without the cache key (tamper and wrong-key tests).
- Log canary test (INV-14).
- Performance: preview open latency with decrypt for 1 MB, 50 MB and 1 GB files (Phase 06).
- Manual per-platform review of OS traces (Windows thumbnail cache and Recent items, Android MediaStore, macOS Quick Look).

## Open questions
- L3 storage form for encrypted objects (envelope with decrypt on open, or a locally encrypted container).
- Default for hiding previews in the app switcher.
- Whether to add a vault lock that clears temp files on inactivity (not in the MVP spec).
