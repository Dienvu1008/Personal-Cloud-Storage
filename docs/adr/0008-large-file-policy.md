# ADR-0008: Large-file policy: reject over limit, no chunking in the MVP

Status: Proposed (implements LD-09, which is locked)
Locked decisions touched: LD-09, rule 11 (no hardcoded provider limits), INV-27 (proposed), spec §8 (capabilities)

## Context
You decided that chunking is out of the MVP: files above the provider's actual limit are rejected with a clear error, and the architecture stays extensible for multipart storage. The limit must come from the provider at runtime. Telegram documentation mentions part-count limits (`upload_max_fileparts_default`, `upload_max_fileparts_premium`) with a 512 KB maximum part size, and the Terms of Service mention "2 GB file uploads" for the free tier. These are informational and can change.

## Decision

### Behavior (MVP)
1. `ProviderCapabilities.max_object_size` is `Known(bytes)` or `Unknown`. Each provider computes it at runtime. Telegram derives it from the account state and TDLib configuration. The source is confirmed in S-04 and recorded in ADR-0013.
2. **Pre-flight check** (INV-27): before any hashing, encryption or network activity for an upload, the transfer engine compares the stored size to the limit. The stored size includes the encryption envelope overhead (computed exactly from the plaintext size and segment size).
3. If larger: fail the job in `PREPARING` as `FAILED_PERMANENT` with the error `E_PROVIDER_FILE_TOO_LARGE { provider, size, limit, limit_source, checked_at }`. The UI explains the limit and offers: keep the file local only, choose another provider, or cancel. No automatic splitting.
4. If the limit is `Unknown`, the engine proceeds and handles a provider rejection as the same permanent error (never a blind retry).
5. The limit is re-read when the account state changes (for example a plan change). A previously rejected file can be retried by the user.
6. The limit is shown in the Storage Providers screen with the time it was read.

### Reserved extension points (design only, no code, no tables in the MVP)
| Point | MVP | Future multipart |
|---|---|---|
| `StorageObject.layout` | Always `WHOLE` | Adds `CHUNKED` |
| `ProviderCapabilities.max_object_size` | Used for rejection | Used to choose the chunk size |
| Chunk model | – | `chunk_manifests(manifest_id, storage_object_id, chunk_count, chunk_size, plaintext_hash, payload_hash)` and `object_chunks(manifest_id, index, size, payload_hash, provider_locator, state, attempt)` |
| Ordering | – | `index` is the authority, unique per manifest, contiguous |
| Retries | Job-level | Per-chunk retry with its own backoff and idempotency key (`job_id`, `index`) |
| Reconstruction | – | Stream chunks in order into a temp file, verify each `payload_hash`, then verify `plaintext_hash`, then atomic rename |
| Encryption | Streaming segments inside one envelope | Segment size is independent of chunk size. Chunk boundaries align to segment boundaries so a chunk can be decrypted independently. |
| Verification and delete | Whole object | Verify per chunk and per object. Delete is all chunks, with partial-failure state `DELETING`. |
| Telegram markers | One message per object | One message per chunk, with a shared marker plus index |
| Manifest | Records `layout = WHOLE` | Records chunk lists (`manifest` schema minor version bump) |

The envelope header and the manifest carry a `layout` field now so that future chunked objects do not break readers.

### What this plan cannot promise
Chunking changes delete, verify, range-download and recovery semantics. A new ADR will be needed when it is scheduled. The reserved fields reduce, but do not remove, migration work.

## Alternatives considered
- Implement chunking now: rejected by you (LD-09).
- Compress to fit: not generally effective and changes the file.
- Hard-code 2 GB: violates rule 11.
- Silently skip large files: violates the no-silent-failure principle.

## Consequences
- Positive: Simple MVP, honest errors, a clear upgrade path.
- Negative: Large videos or archives cannot go to Telegram until chunking exists.

## Validation
- Unit tests: limit known, limit unknown, size equals limit, size one byte over, envelope overhead pushing a file over the limit, limit changing between checks.
- S-04: find the runtime limit source, and test an upload just over the limit on a test DC.
- Local Disk provider: `max_object_size` is `Known(free space or unlimited)` and still tested through the same code path.

## Open questions
- The exact TDLib source for the limit and how Premium status changes it.
- Whether Telegram counts the envelope header and padding against the limit (it counts the file as uploaded, so yes).
