# Security Model

Status: proposed design. Algorithms named in the spec are locked (LD-12). Everything else needs approval. Parameters marked "to benchmark" are not final.

## 1. Assets to protect

| Asset | Sensitivity | Where it lives |
|---|---|---|
| File content | High | Providers, cache, local disk |
| File names, folder structure, tags | Medium to high | Catalog database, manifest, provider (names) |
| Content hashes | Medium (enable known-file confirmation) | Catalog, manifest |
| Telegram session and TDLib database | Critical (account takeover) | TDLib database directory |
| `api_hash` | Low (extractable from any distributed client) | Build or config |
| Master key, DEKs, recovery key, passphrase | Critical | Keystore, memory, user's offline storage |
| Recovery manifest | High | User-chosen location, optionally Telegram |
| Logs and diagnostics | Medium | Local files |

## 2. Threats

| ID | Threat | Mitigation |
|---|---|---|
| T-01 | Device theft or offline disk access | OS full-disk encryption (baseline). DB at-rest protection (ADR-0006). TDLib database key in OS keystore. |
| T-02 | Other local process or user reads app data | Restrictive file permissions. Keys only in the keystore. App-private directories on mobile. |
| T-03 | Telegram or a network observer reads content | Optional client-side encryption (this document). TLS and MTProto are in the transport but do not make Telegram unable to read cloud-chat content. |
| T-04 | Remote object swapped or corrupted | `payload_hash` check on download. AEAD tags. Verification levels. |
| T-05 | Metadata leakage to Telegram when encrypted | Opaque remote filename and caption in encrypted mode (F-10). |
| T-06 | Credential leakage in logs, crash reports, Git | Redaction, wrapper types, secret scanning (INV-14, rule 27). |
| T-07 | Key loss | Recovery key slot. Confirmation before first encrypted upload (ADR-0010). |
| T-08 | Weak passphrase and offline guessing | Argon2id, strength check. Passphrase slots are never uploaded by default (INV-20). |
| T-09 | Malicious or corrupted manifest on import | Strict validation, size limits, AEAD authentication, no code execution, fuzzing. |
| T-10 | Path traversal and unsafe names from remote or imported data | Normalization and containment checks in the Local Disk adapter and the exporter. |
| T-11 | Account ban by flooding or abuse patterns | Concurrency limits and FLOOD_WAIT obedience. |
| T-12 | Supply chain (dependencies, native libraries) | Pinned versions, `cargo-deny`, TDLib built from a pinned commit with a recorded checksum. |
| T-13 | Memory exposure of keys | `zeroize` on drop. Minimized key lifetime. No keys in Dart. |
| T-14 | Tampering with downloaded content before verification | Verification before the atomic move. Cache entries are verified at creation. |

Not in scope: nation-state attackers, malware with administrator access, and a compromised OS keystore.

## 3. Credential and session handling

| Item | Rule |
|---|---|
| `api_id` and `api_hash` | Never committed. Supplied via build-time configuration or user config outside Git. See [platform matrix §5](../02-architecture/platform-toolchain-matrix.md). |
| TDLib `database_encryption_key` | 256-bit random, generated on first run, stored in the OS keystore. Passed to `setTdlibParameters`. |
| TDLib directories | Under the app-private data directory. Deleted on account logout. |
| Telegram login code, 2FA password | Passed to TDLib and never stored or logged. Telegram asks clients to invalidate codes that are forwarded or screenshotted (`account.invalidateSignInCodes`). Evaluate TDLib support in S-04. |
| Account records | Store `secret_ref` only (a handle), never the secret. |
| Keystore on Android | Shim over Android Keystore through JNI. Spike S-06. |

## 3a. Encryption is opt-in (AQ-09)
Encryption is off by default and is configured per provider. Enabling it affects new uploads to that provider only. It is never enabled silently, for existing files, or as a side effect of any other action. No encrypted upload is created until the recovery key has been shown and the user has passed the retype confirmation (`recovery_state = CONFIRMED`). Confirmation proves the user can read the key. It does not prove an off-device backup exists, and the UI says so (ADR-0010).

## 3b. Plaintext after decryption (AQ-10)
Decrypted content for previews and "open" exists only in memory or in registered, app-private temporary files with random names. Previews and cache entries of encrypted objects are encrypted at rest under a key derived from the master key. Temp files are removed after use, at startup, on logout and on "clear temporary files". Secure erasure on SSDs is not claimed. External-app opens and exports leave PCS control and the UI says so. Full rules: [ADR-0017](../adr/0017-local-preview-and-temporary-file-handling.md).

## 4. Key hierarchy (ADR-0010)

```text
Recovery Key (RK, 256-bit random, shown once, user-held offline)
Passphrase  (optional, user-held)
        │  HKDF-SHA256                 │  Argon2id
        ▼                              ▼
   KEK_recovery                     KEK_passphrase
        │   AES-256-GCM wrap           │   AES-256-GCM wrap
        └─────────────┬────────────────┘
                      ▼
              Master Key (MK, 256-bit random, generation = key_id)
                      │   wraps (AES-256-GCM, AAD = asset_id | version | key_id)
                      ▼
              Per-file DEK (256-bit random)  →  encrypts file payload
```

- **Key bundle**: a small, versioned structure holding the wrapped MK once per slot, KDF parameters, `key_id`, and a verifier. It holds no plaintext key.
- **Device unlock**: the MK is also stored in the OS keystore so the user does not retype the recovery key on each launch. Losing the device keystore is recoverable through a slot.
- **Slots**: `RECOVERY_KEY` (default, mandatory) and `PASSPHRASE` (optional). Adding or changing a slot re-wraps the MK only. Files are untouched.
- **Rotation**: MK rotation is not automatic. A new `key_id` can be created for new files. Re-encrypting old files is an explicit, resumable job that re-uploads them.
- **Remote copy of the bundle**: only the `RECOVERY_KEY` slot may be uploaded, and only with the user's consent (INV-20).
- **Recovery key encoding**: 256 bits with a checksum, shown as grouped Base32 or as BIP-39 words [decision pending in ADR-0010].
- **Forced confirmation**: the user must retype selected groups of the recovery key before recovery counts as configured and before the first encrypted upload (INV-26). The state is `NOT_CONFIGURED → KEY_GENERATED → CONFIRMED`, with `NEEDS_ATTENTION` when a later change needs the user.
- **Honest failure**: if the MK and every slot are gone, encrypted files are unrecoverable. The UI says so before the user enables encryption. Telegram cannot restore them.

## 5. Encryption envelope `PCS_ENVELOPE_V1`

Per-file layout (to be fixed in Phase 07):

```text
Header (authenticated, not encrypted)
  magic "PCSE" | envelope_version | algorithm id (AES-256-GCM-STREAM) | segment_size
  key_id | wrapped_DEK (nonce + ciphertext + tag) | nonce_prefix | header_length
  AAD binding: asset_id | asset_version | plaintext_size (declared)
Payload
  segment 0 .. n: AES-256-GCM, nonce = nonce_prefix(7 B) | counter(4 B) | last_flag(1 B)
  segment size 1 MiB [to benchmark], final segment flagged to detect truncation
Trailer
  none (the last-segment flag and declared size provide completeness)
```

Properties:

- Streaming: no full-file buffering (rule 7).
- Per-file random DEK, so nonce counters never repeat under one key.
- The header is bound to `asset_id` and `version` through AAD, so a payload cannot be swapped between assets.
- The algorithm id and version allow later algorithms (for example XChaCha20-Poly1305 for devices without AES hardware) without a format break.

The envelope parser is a fuzz target.

## 6. Hash model (ADR-0007)

| Hash | Computed over | Computed when | Used for |
|---|---|---|---|
| `plaintext_hash` | Original bytes | At import and on any content change | End-to-end identity. Detect content change at the source. After download and decrypt, verify the restored bytes. Local deduplication. |
| `payload_hash` | Bytes stored at the provider (equal to `plaintext_hash` when unencrypted) | After encryption, before upload | Verify the transferred or stored object **without the key**. Detect remote corruption or swapping. Check a download before decryption. |

Verification levels (INV-22):

1. `VERIFIED_SIZE`: the provider reports a size equal to the expected payload size. Cheap. Does not prove content.
2. `VERIFIED_HASH`: the payload was downloaded back and its SHA-256 matched `payload_hash`, or the provider returned a trusted hash. Telegram provides no content hash that I found, so this means a round-trip download. It is costly, so it is offered per file and as a scheduled sample, not forced on every upload. A policy setting chooses `size` or `hash` verification at upload completion.
3. The AEAD tags authenticate each segment during decryption, which gives integrity of the decrypted bytes even without `payload_hash`.

An upload response alone never produces a verified status (INV-07).

Privacy note: `plaintext_hash` is stored locally and in the encrypted manifest. It is never put in remote captions or filenames in encrypted mode, because it would let anyone with the remote object test whether you hold a known file.

## 7. SQLite protection (ADR-0006)

Not decided. See the comparison in ADR-0006. The current leaning is SQLCipher Community Edition with a random 256-bit key held in the OS keystore, on top of OS disk encryption, with no field-level encryption in the MVP. The alternative is OS-level protection with documented residual risk.

## 8. Recovery manifest security

- Encrypted by default using a key derived from the MK (so it needs the recovery key to open on a new device). A plaintext export exists for users who ask, with a warning.
- Contains no keys, sessions or credentials (INV-25).
- Authenticated as a whole, with per-section digests.
- A size and entry-count cap protects the importer.

## 9. Logging and diagnostics

- Structured logs. Redaction layer with a denylist (`api_hash`, `phone`, `code`, `password`, `key`, `session`, `token`).
- Diagnostic bundles are generated locally, exclude content and secrets, and are shared only by the user's action.
- Crash handling does not upload anything.

## 10. Local Disk security

- Imports and exports normalize and validate paths, reject traversal, and avoid following symlinks outside the chosen root unless the user allows it.
- Deleting from the provider moves to the OS trash where available, as a safe default, and is a distinct operation from catalog removal (INV-10).

## 11. Platform notes

| Platform | Notes |
|---|---|
| Windows | Credential Manager (DPAPI) for keys. Per-user app data directory. |
| Android | Keystore through a shim. App-private storage. Scoped storage for user files. `FLAG_SECURE` for sensitive screens is optional. |
| Linux | Secret Service may be absent in minimal environments. Provide a fallback that requires the passphrase slot [UNVERIFIED]. |
| macOS and iOS | Keychain. Data protection classes may make the database unreadable when the device is locked, which affects background work [UNVERIFIED]. |

## 12. Security acceptance criteria (Phase 07)

- Encrypted content is unreadable without the key. Tested with tampering at every byte region of the envelope.
- Fresh-install recovery succeeds with the recovery key and manifest.
- No secret appears in logs, in the manifest or in Git history (canary tests, Gitleaks).
- Integrity failures are detectable and visible in the UI.
