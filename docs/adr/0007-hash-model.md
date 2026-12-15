# ADR-0007: Hash model: `plaintext_hash` and `payload_hash`

Status: Proposed (AQ-01)
Locked decisions touched: LD-12 (SHA-256), spec §7 (`content_hash`), §15 (distinguish local source hash, encrypted payload hash, remote transfer verification), INV-07

## Context
The spec has one `content_hash` on `FileAsset` and on `StorageObject`. It also says to distinguish the local source hash, the encrypted payload hash and remote transfer verification. One field cannot do all three. When a file is encrypted, the hash of the original and the hash of the stored bytes differ, and different checks need different ones.

## Decision
Replace `content_hash` with two fields:

| Field | Where | Meaning |
|---|---|---|
| `plaintext_hash` | `FileAsset` (current version) and `StorageObject` (the version it holds) | SHA-256 of the original file bytes |
| `payload_hash` | `StorageObject` | SHA-256 of the bytes stored at the provider. Equal to `plaintext_hash` when `encryption_mode = NONE`. |

Plus `hash_algo` (default `SHA256`), `encryption_mode`, `key_id`, `size_bytes` (stored size) and `asset_version` on the storage object.

### How each hash is used

| Check | Uses | Needs the key? |
|---|---|---|
| Local file changed since import or upload | Compare the current local file's SHA-256 with `plaintext_hash` | No |
| Upload preparation | Compute `plaintext_hash`, then encrypt, then compute `payload_hash` while streaming the ciphertext to a temp file | – |
| Remote verification, level `VERIFIED_SIZE` | Provider-reported size equals stored size | No |
| Remote verification, level `VERIFIED_HASH` | Download the payload, SHA-256 equals `payload_hash` (or a trusted provider hash equals it) | **No**. This is why `payload_hash` exists |
| Download | Verify `payload_hash` on the raw payload first, then decrypt (AEAD tags authenticate each segment), then compare the SHA-256 of the output with `plaintext_hash` | Decrypt needs the key |
| Dedup suggestion | Same `plaintext_hash` across assets, local only | No |
| Manifest | Both are recorded | – |

### Privacy and safety rules
- Neither hash is written to remote filenames or captions in encrypted mode.
- A hash is never trusted to claim a verification status on its own. `VERIFIED_HASH` is set only by a completed verify operation (INV-22).
- Both hashes are computed with streaming, bounded buffers.
- An unencrypted object stores two equal values. The redundancy costs 32 bytes per object and keeps the verification code path uniform.

## Alternatives considered
- Single `content_hash` with a mode flag: ambiguous, hard to query and easy to misuse.
- BLAKE3 for speed: spec locks SHA-256 (LD-12). BLAKE3 stays available for non-integrity uses such as quick duplicate prefilters, if ever needed.
- A separate `hashes` table: more joins for a core path, with little benefit.
- Hash of the plaintext only: cannot verify remote objects without the key, and an encrypted remote swap would only be detected at decryption time.

## Consequences
- Positive: Remote integrity can be checked without the key. Restored files are checked end to end. Clear semantics for UI messages ("remote copy damaged" vs "restored file mismatch").
- Negative: Two hashes to maintain. Content changes must invalidate stored hashes consistently (version increments).
- Honest limit: Telegram provides no content hash that I found. `VERIFIED_HASH` for Telegram requires re-downloading the object, which costs time and traffic. Verification policy is therefore configurable (`size` at completion, `hash` on demand or sampled).

## Validation
- Unit tests: hash fields for encrypted and unencrypted flows, mismatch detection at each stage, and all cases of INV-21 and INV-22.
- Fault test: flip a byte in a stored payload and confirm detection before and after decryption.

## Open questions
None.
