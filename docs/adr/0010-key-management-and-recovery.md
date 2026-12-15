# ADR-0010: Key architecture: recovery KEK, random per-file DEKs, discoverable key metadata

Status: Proposed. **Approved directions:** AQ-09 (opt-in encryption, explicit confirmation, no silent enablement), the **BIP-39 24-word phrase from 256-bit CSPRNG entropy**, and (Step 4) the **KEK model in this revision**. Details below are implemented in Phase 01 and tested; the ADR moves to Accepted when you approve it.
Locked decisions touched: LD-12 (AES-256-GCM, SHA-256), INV-20, INV-26, spec §15
Supersedes: the previous revision, which derived a master key `MK` straight from the phrase and subkeys from `MK`.

## Context
You asked that the recovery-derived key be a **Key Encryption Key (KEK)**, that every file get an **independent random Data Encryption Key (DEK)** protected by that KEK, that nonce uniqueness be enforced, that key identifiers stay discoverable during recovery, and that rotation avoid re-encrypting file contents where the design permits. No mnemonic, BIP-39 seed or raw entropy may be used directly as a file encryption key. You also asked for a clear separation of four recovery capabilities.

## Decision

### 1. The phrase (unchanged, approved)
24 BIP-39 English words encode `E`, 32 bytes from the OS CSPRNG (256 bits plus an 8-bit checksum). The phrase is only an **encoding of `E`**. PCS does not use the BIP-39 seed (PBKDF2) or a BIP-39 passphrase. `E` is never a key. `E` and the phrase are never stored. Display, hygiene and confirmation rules are as in the previous revision: shown once, no copy button by default, warning that it is not a wallet seed, retype confirmation before encrypted uploads (INV-26).

### 2. Key hierarchy (scheme v1)

```text
E (32 B, CSPRNG)  ──encoded as──▶  24 BIP-39 words (user keeps)
  │ HKDF-Extract(salt = "PCS-RK-SALT-v1", IKM = E)  →  PRK_g          (g = generation, identified by key_id, 16 random bytes)
  ├─ HKDF-Expand(PRK_g, "pcs/v1/recovery-kek"  || 0x00 || key_id, 32)  →  RKEK_g   the recovery KEK
  └─ HKDF-Expand(PRK_g, "pcs/v1/fingerprint"   || 0x00 || key_id, 32)  →  FPR_g    first 8 bytes stored as the key fingerprint
RKEK_g ──AES-256-GCM wrap──▶ DEK_f   (DEK_f = 32 random bytes, one per encrypted artifact: each file version, and the manifest)
DEK_f  ──AES-256-GCM (segmented stream)──▶ payload
```

- **Domain separation.** Labels are a closed registry `pcs/v1/<purpose>`. HKDF `info` = `label || 0x00 || key_id`. A label is never reused. The HKDF salt is a fixed, versioned constant. A random salt is not needed because `E` is uniform 256-bit key material (RFC 5869 §3.1).
- **`RKEK_g` is a KEK.** It wraps DEKs and generation-chain entries only. It never encrypts content. The mnemonic, the seed and `E` are never used as file keys.
- **DEKs are random and independent.** Each file version gets a new DEK. The manifest gets its own DEK. No DEK is derived from anything.
- **Independent keys, not derived from `E`:** the database key, the TDLib database key and any device-local cache key are random and live in the OS keystore. Previews and caches are rebuildable and are not recoverable by design.
- Passphrase slots (Argon2id) are **not in Phase 01** and return in Phase 07 as an additional way to unlock a locally stored `RKEK_g`. They are never the recovery factor.

### 3. Wrapping, AAD and nonce uniqueness
- `wrapped_dek = AES-256-GCM(RKEK_g, nonce, DEK, AAD)`, `AAD = "pcs/v1/dek" 0x00 key_id asset_id asset_version envelope_version scheme_version` (for the manifest: the manifest id and generation instead of the asset). The wrap is therefore bound to the object and cannot be moved to another file.
- **Wrap nonces** are 96-bit CSPRNG values and are **claimed in a ledger before use**. The ledger is a table with `UNIQUE(key_id, nonce)`. A claim that collides is retried with a new nonce, bounded at 8 tries, then the operation fails. This enforces uniqueness for every `RKEK_g` wrap even across crashes and restarts.
- **Payload nonces** under one DEK are `nonce_prefix (7 random bytes) || segment_counter (u32, big endian) || last_flag (1 byte)`. The counter is strictly increasing and bounded. Overflow is an error. Because every DEK is unique and used for one file version, nonce uniqueness is structural, and a test proves that no (DEK, nonce) pair repeats.
- Every artifact is authenticated: a tampered header, wrapped DEK, segment, truncation or reordering fails decryption with no partial plaintext released as complete (INV-09).

### 4. Where key and wrapped-key metadata live (and why)
| Place | Content | Purpose |
|---|---|---|
| **Envelope header** (in the stored object) | `scheme_version`, `envelope_version`, `key_id`, 8-byte `fingerprint`, wrap nonce, `wrapped_dek`, `asset_id`, `asset_version`, segment parameters | Makes the object self-describing. The key id is **discoverable from the object itself** on a clean install. |
| **Catalog** `storage_objects` | `key_id`, `scheme_version`, `envelope_version`, `wrapped_dek`, `wrap_nonce` | Fast local use, rewrap on rotation |
| **Catalog** `key_generations`, `key_chain`, `key_wrap_nonces` | generation metadata (key id, fingerprint, created time, state), chain entries, nonce ledger | Rotation and uniqueness |
| **Manifest** | the same fields per storage object, plus the generations and chain records | Recovery with structure |
| **Key bundle** (export) | `key_generations` + `key_chain` only. **No key material in clear.** | Carry the chain with the manifest or a provider copy |

### 5. Rotation without re-encrypting content
A new generation `g+1` has a **new phrase** (`E'`, new `key_id'`, `RKEK_{g+1}`).
1. New artifacts use `RKEK_{g+1}`.
2. **Chain entry:** `RKEK_g` is wrapped under `RKEK_{g+1}` (`AES-256-GCM`, AAD binds `key_id_g` and `key_id_{g+1}`, nonce claimed in the ledger) and stored in `key_chain`. Holding the newest phrase therefore unlocks all earlier generations **if the chain is available**.
3. **No content is re-encrypted and no stored object is modified.** Objects keep headers naming the old `key_id`, which the chain resolves.
4. Optional local **rewrap job**: unwrap each catalog `wrapped_dek` with `RKEK_g` and wrap with `RKEK_{g+1}`, updating the catalog and the next manifest. This is cheap, local and not required for reading.
5. Limits stated honestly: (a) a clean install holding **only** the newest phrase and **no chain** cannot read old-generation objects until it also has the older phrase or the chain; (b) rotation does not protect old files if the **old phrase** leaked. That needs re-encryption (explicit, resumable job, re-upload); (c) remote envelope headers still name the old generation until their objects are re-uploaded.

### 6. The four recovery capabilities (what is possible, and with what)

| # | Capability | Needs the phrase | Needs the provider data | Needs a manifest | Where the information comes from |
|---|---|---|---|---|---|
| 1 | **Recover encryption keys** | Yes | No | No (the chain, if it exists, is optional and only for older generations) | `E` → `RKEK_g` with `key_id` from an object header or the bundle |
| 2 | **Discover encrypted objects** | No | Yes (listing) | No | Provider listing: objects carry the PCS marker and the `PCSE` envelope magic |
| 3 | **Reconstruct asset identity and file metadata** (asset id, version, original name, MIME type, size, plaintext hash) | Yes (to unwrap the DEK) | Yes | No | Header (`asset_id`, `asset_version`, `key_id`) plus the **encrypted metadata segment** (name, MIME, size, hash, created time) inside the object |
| 4 | **Reconstruct folders, entry placement, multiple entries per asset, collections and tags** | Only if the manifest is encrypted | No | **Yes** | Manifest only. It cannot be derived from stored objects |

Result matrix, demonstrated by the clean-install tests:

| Situation | Keys | Objects found | Asset identity and metadata | Folders and entries |
|---|---|---|---|---|
| Phrase + provider data, **no manifest** | Yes | Yes | **Yes** (names, sizes, hashes, ids) | **No.** Assets land in a "Recovered" folder, one entry each |
| Phrase + provider data + **manifest** | Yes | Yes | Yes | **Yes** (full structure) |
| Provider data + manifest, **no phrase** (encrypted objects) | **No** | Yes | No for encrypted objects | Structure only if the manifest is plaintext. Content unreadable |
| Phrase only, no provider data | Yes | No | No | No. Nothing to recover |
| Provider data only | No | Yes (opaque) | Unencrypted objects: partially, from sidecar metadata. Encrypted: no | No |
| Wrong or mistyped phrase | No (rejected) | Yes | No | No |

For **unencrypted** objects, discovery and identity come from the provider-visible sidecar or caption (asset id, version, name) without any key. Folders still need a manifest.

### 7. Opt-in, scope and confirmation (approved, unchanged)
- Off by default. Policy per provider: `OFF`, `ON_FOR_NEW_UPLOADS`, `PER_UPLOAD_PROMPT`. It affects new uploads only and is never retroactive. **Phase 01 does not enable encryption by default for any provider or file.**
- `recovery_state`: `NOT_CONFIGURED → KEY_GENERATED → CONFIRMED ↔ NEEDS_ATTENTION`. No encrypted upload exists before `CONFIRMED` (INV-26). Confirmation retypes selected words. It proves the user can read the phrase, not that an off-device copy exists.

### 8. Label registry (closed, changes need a new ADR)
| Label | Input | Output |
|---|---|---|
| `pcs/v1/recovery-kek` | `PRK_g` | `RKEK_g`, 32 bytes |
| `pcs/v1/fingerprint` | `PRK_g` | 32 bytes, first 8 stored |
| `pcs/v1/dek` (AAD label, not a KDF label) | – | binds wrapped DEKs |
| `pcs/v1/chain` (AAD label) | – | binds chain entries |

## Alternatives considered
| Option | Verdict |
|---|---|
| Derive a master key from the phrase and file keys from it (previous revision) | Replaced by your KEK model. |
| Derive every file key from the phrase | Rejected by you. |
| Random master key wrapped by the phrase KEK | Cannot recover with only the phrase unless the wrapped key was kept somewhere. The KEK model here keeps the phrase sufficient for new generations because wrapped DEKs live in the object header. |
| Store wrapped DEKs only in the catalog | Not discoverable on a clean install. Headers carry them. |
| Rewrap every DEK on rotation including remote headers | Needs re-upload of every object. The chain avoids it. |
| Random nonces without a ledger | Allowed by NIST up to a bound, but you asked for enforcement. The ledger enforces it. |
| BIP-39 seed or passphrase as key | Rejected. |

## Consequences
- Positive: the phrase is only a KEK root. DEKs are independent. Objects are self-describing. Rotation needs no content rewrite. The four recovery capabilities are separated and testable.
- Negative: the phrase is a long-term root secret for its generation. Without the chain, old generations need their own phrase. Header fields (asset id, version) are visible to the provider (random UUIDs, no names).
- Risks: R-07 (key loss), R-30 (phrase mishandling).

## Validation (implemented in Phase 01, see the evidence document)
| Test | Covers |
|---|---|
| K-1 key generation | entropy length, distinct generations, CSPRNG failure handling, fingerprint stability |
| K-2 wrap and unwrap | round trip, AAD binding (wrong asset, version, key id fail), tamper |
| K-3 nonce uniqueness | ledger rejects duplicates, bounded retry, no repeated (DEK, nonce) over many segments |
| K-4 envelope | encrypt and decrypt streams, truncation, reordering, header corruption, wrong key |
| K-5 rotation | chain entry, old objects readable with new phrase, no object modified, rewrap job, old phrase alone still reads old objects |
| K-6 incorrect mnemonic | wrong entropy, bad checksum, wrong word count rejected, nothing derived |
| K-7 corrupted metadata | tampered header, chain entry, catalog wrapped DEK, bundle |
| K-8 clean-install recovery matrix | the table in section 6, each row, with and without manifest |
| K-9 no secrets in logs | canary key material and phrase never appear in captured logs |
| K-10 BIP-39 encoding algorithm | entropy to indices with checksum, using vectors derivable from SHA-256 (zero and all-ones entropy) |

**Dependency still requiring your approval:** the **official BIP-39 English wordlist** (2048 words) or a BIP-39 crate. Phase 01 implements the encoding algorithm against a `Wordlist` trait and tests it with index vectors. The official word text is not vendored until you approve a source. Until then the app cannot show real words (acceptable, since no UI flow uses it in Phase 01).

## Open questions
- Confirmation mechanism details (Phase 07).
- Whether a rewrap job should also be offered for remote headers by re-upload (explicit, costly).
- Linux without a keystore.
