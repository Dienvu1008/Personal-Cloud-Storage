# ADR-0010: Key hierarchy, recovery phrase and derivation scheme v1

Status: Proposed. **Approved directions** (Step 2 and Step 3): AQ-09 (opt-in encryption, user-controlled recovery key, explicit confirmation, no silent enablement) and the recovery-key format: **BIP-39, 24 English words, from 256 bits of cryptographically secure random entropy.** The **derivation and wrapping scheme in section 3 is new and needs your review**, as you asked for a documented, versioned scheme with domain separation.
Locked decisions touched: LD-12 (AES-256-GCM, Argon2id, SHA-256), INV-20, INV-26, spec §15

## Context
Requirements: random per-file keys, Argon2id for passphrase-derived keys, a versioned envelope, a documented recovery mechanism, no assumption that Telegram can recover a key, no dependence only on Telegram or a PCS server, and a recovery that works on a **clean installation without the original local database**.

## Decision

### 1. Encryption is opt-in, scoped and explicit (approved, unchanged)
- Encryption is off by default. Policy per `StorageProvider`: `OFF`, `ON_FOR_NEW_UPLOADS`, `PER_UPLOAD_PROMPT`. It affects new uploads to that provider only, never existing objects. Re-encrypting existing objects is a separate explicit job.
- Turning it on never happens as a side effect. Changes write `audit_events`. The UI marks every encrypted object.

### 2. The recovery phrase: BIP-39, 24 English words
- **Generation.** `E` = 32 bytes from the operating system CSPRNG. The mnemonic is the BIP-39 English encoding of `E`: 256 bits of entropy plus an 8-bit checksum (the first byte of SHA-256(`E`)) gives 264 bits, which is 24 words of 11 bits each.
- **The mnemonic is only an encoding of `E`.** PCS does **not** use the BIP-39 seed (the PBKDF2-HMAC-SHA512 output of the words), and does **not** use a BIP-39 passphrase ("25th word"). PCS decodes the words back to `E` and derives keys from `E` through the scheme in section 3. **No key is ever the mnemonic text, the words as bytes, or the BIP-39 seed.**
- **Input handling.** Unicode NFKD, lower-case, collapse whitespace, each word must be in the English list of 2048 words, the checksum must validate. Invalid input is rejected with a typo hint (nearest word) and never partially accepted. The UI offers autocomplete by prefix so users type only the first letters.
- **Display.** Shown once, numbered 1 to 24, in a screen that blocks screenshots where the platform allows (`FLAG_SECURE` on Android), with no copy-to-clipboard button by default. Print and "save to a text file I choose" are offered with a warning. The text states: this phrase protects your PCS encrypted files. It is **not** a cryptocurrency wallet seed. Never type it into any website, wallet or other app. Anyone with it can read your encrypted files. PCS cannot recover it.
- **Storage.** PCS never stores the phrase or `E`. It stores only the non-secret check value `C` (section 3).
- **Why BIP-39 here:** a standard, widely implemented, checksummed, handwritable encoding, with official test vectors. The risk is that users associate it with wallets. The warning text and the label "PCS recovery phrase" address that.

### 3. Derivation and wrapping scheme v1 (new, `scheme_version = 1`)

All derivations use **HKDF-SHA256 (RFC 5869)**. All AEAD uses **AES-256-GCM** with a random 96-bit nonce from the CSPRNG. All secrets are zeroized after use. The scheme version is stored in the key bundle metadata and in every envelope header, so a future scheme can coexist.

**3.1 Domain separation rules**
1. Every derived key has a unique **label** of the form `pcs/v1/<purpose>`. Labels are a closed registry (3.5). A label is never reused for another purpose or another algorithm.
2. HKDF `info` = `label || 0x00 || context`, where the context binds the key to its generation (`key_id`, 16 bytes) and, where relevant, to the object (for example `asset_id`).
3. HKDF `salt` is a fixed, versioned constant per root: `"PCS-RK-SALT-v1"` for the recovery root, `"PCS-SUB-SALT-v1"` for subkeys. A random salt is unnecessary because the input is uniformly random 256-bit key material (RFC 5869 section 3.1).
4. Keys derived with different labels are independent. Compromise of a purpose-specific subkey does not reveal the root.
5. Output length is stated explicitly (32 bytes unless noted).

**3.2 From the phrase to the master key (the recovery path)**
```text
E            = decode(24 words)                       (32 bytes)
PRK_rk       = HKDF-Extract(salt = "PCS-RK-SALT-v1", IKM = E)
MK           = HKDF-Expand(PRK_rk, "pcs/v1/mk"        || 0x00 || key_id, 32)
C            = HKDF-Expand(PRK_rk, "pcs/v1/rk-check"  || 0x00 || key_id, 32)    # stored, non-secret check value
```
- `key_id` is a random 16-byte generation identifier created with `E`. It is stored in the key bundle metadata and **in every envelope header**, so a file says which generation it needs.
- `C` is stored so the app can validate a typed phrase without holding any key. It is an HKDF output under a different label from `MK`, so it reveals nothing about `MK` (PRF security of HKDF).
- **A recovery on a clean installation needs only the 24 words and the encrypted objects.** The envelope header carries `key_id` and a fingerprint (3.4), so `MK` is derived on demand. No local database, manifest or key bundle is required to read files.

**3.3 Subkeys from the master key**
```text
PRK_mk       = HKDF-Extract(salt = "PCS-SUB-SALT-v1", IKM = MK)
K_dek_wrap   = HKDF-Expand(PRK_mk, "pcs/v1/dek-wrap"      || 0x00 || key_id, 32)
K_manifest   = HKDF-Expand(PRK_mk, "pcs/v1/manifest"      || 0x00 || key_id, 32)
K_cache      = HKDF-Expand(PRK_mk, "pcs/v1/cache"         || 0x00 || key_id, 32)
K_fpr        = HKDF-Expand(PRK_mk, "pcs/v1/key-fingerprint"|| 0x00 || key_id, 32)
K_chain      = HKDF-Expand(PRK_mk, "pcs/v1/key-chain"     || 0x00 || key_id, 32)
```

**3.4 Per-file keys and the envelope header**
- `DEK` = 32 random bytes per file version (CSPRNG). Never derived.
- The DEK is wrapped: `wrapped_DEK = AES-256-GCM(K_dek_wrap, nonce, DEK, AAD)` with `AAD = "pcs/v1/dek" || 0x00 || key_id || asset_id || asset_version || envelope_version || scheme_version`. Binding to `asset_id` and `asset_version` prevents moving a wrapped key between files.
- The envelope header (authenticated, not encrypted) holds `scheme_version`, `key_id`, the fingerprint `fpr = first 8 bytes of HMAC-SHA256(K_fpr, "pcs/v1/fpr" || key_id)`, the wrapped DEK and nonce, and the segment parameters (security-model §5). The fingerprint lets recovery tell which phrase fits a file without trial decryption. It leaks only that two files share a generation.
- Payload is encrypted with the DEK in AES-256-GCM segments (security-model §5).

**3.5 Label registry (closed list, changes need a new ADR)**

| Label | Input key | Output | Used for |
|---|---|---|---|
| `pcs/v1/mk` | `E` (via `PRK_rk`) | Master key | Root of all file and manifest keys |
| `pcs/v1/rk-check` | `E` | 32-byte check value | Validate a typed phrase |
| `pcs/v1/dek-wrap` | `MK` | AES-256-GCM key | Wrap per-file DEKs |
| `pcs/v1/manifest` | `MK` | AES-256-GCM key | Encrypt the recovery manifest (ADR-0009) |
| `pcs/v1/cache` | `MK` | AES-256-GCM key | Encrypt previews and cache entries (ADR-0017) |
| `pcs/v1/key-fingerprint` | `MK` | HMAC key | Envelope header fingerprint |
| `pcs/v1/key-chain` | `MK` | AES-256-GCM key | Wrap older master keys under a newer one |
| `pcs/v1/slot-pass-kek` | Argon2id output | AES-256-GCM key | Passphrase slot (3.6) |

The database encryption key (ADR-0006) and the TDLib database key are **independent random keys** held in the OS keystore. They are not derived from `E` or `MK`, so losing the phrase never reveals them and recovering the phrase never depends on them.

**3.6 Optional passphrase slot (wrapping)**
```text
KEK_in   = Argon2id(NFKC(passphrase), salt = 16 random bytes, m, t, p, 32 bytes)      # parameters stored with the slot
KEK_pass = HKDF-Expand(HKDF-Extract("PCS-SUB-SALT-v1", KEK_in), "pcs/v1/slot-pass-kek" || 0x00 || key_id, 32)
slot     = AES-256-GCM(KEK_pass, nonce, MK, AAD = "pcs/v1/slot" || key_id || slot_id || "PASSPHRASE" || kdf_params)
```
- The passphrase slot is a convenience unlock on a new device when the user prefers a passphrase. It **wraps** `MK` because a passphrase cannot be the root of `MK` without weakening it.
- The passphrase slot is **never uploaded** by default, and only with an explicit opt-in and a strength check (INV-20).
- Argon2id starting parameters: `m = 64 MiB`, `t = 3`, `p = 1`, calibrated on the weakest supported device for about 0.5 to 1 s, never below current OWASP guidance [confirm value at implementation].

**3.7 Rotation and the key chain**
- A new generation means a **new phrase**: new `E2`, new `key_id2`, `MK2`. New files use `MK2`.
- Older generations stay readable. `MK1` is wrapped under `MK2` as `AES-256-GCM(K_chain(MK2), nonce, MK1, AAD = "pcs/v1/chain" || key_id1 || key_id2)` and kept in the key bundle. Therefore the **newest** phrase recovers all generations if the chain is available, and each generation's own phrase always recovers its own files.
- Re-encrypting old files is an explicit resumable job (re-upload).
- If the user loses the phrase but the device keystore still holds `MK`, the user generates a new generation (new phrase), confirms it, and the chain wraps the old `MK`. Until confirmed, `recovery_state = NEEDS_ATTENTION` and new encrypted uploads are blocked.

**3.8 Key bundle contents** (local, exportable with the manifest)
Generations list (`key_id`, `scheme_version`, `C`, created_at), key-chain wraps, passphrase slot wraps (if any), KDF parameters. **It contains no plaintext key and nothing derived from `E` that would reveal `MK`.** Because the phrase alone recovers `MK`, the bundle is **not required** for recovery of the newest generation. It only improves convenience (chains, passphrase slots).

**3.9 Why the master key is derived from the phrase and not wrapped (decision for your review)**

| Option | Recovery with only the 24 words on a clean install | Notes |
|---|---|---|
| **A. Random `MK`, wrapped by a key derived from the phrase** (my earlier proposal) | **No.** Needs the wrapped bundle from the old database, a manifest or a provider copy. If every bundle copy is lost, the phrase recovers nothing. | More flexible rotation of the recovery factor without a new `MK` |
| **B. `MK` derived from the phrase** (this scheme) | **Yes.** Words plus encrypted objects are enough. | A new phrase means a new generation and a key chain. The phrase is a long-term root secret. |

You asked for recovery on a clean installation without the original local database, which B satisfies in the worst case. A can be restored by changing section 3.2 only. This is the point I most want you to review.

### 4. Recovery readiness state machine (approved, unchanged)
`NOT_CONFIGURED → KEY_GENERATED → CONFIRMED ↔ NEEDS_ATTENTION` in `key_bundle_meta`.

Confirmation (INV-26):
1. The 24 words are shown once.
2. The user ticks: "I have stored this recovery phrase somewhere safe. If I lose it and my devices, my encrypted files cannot be recovered. Telegram and PCS cannot recover them."
3. The user **retypes** a random selection of three words, asked by position (for example words 4, 11 and 19). Wrong answers do not advance. Skipping is not offered.
4. The app validates the retyped words against `C` through the derivation above (words are mapped into the full phrase only inside the confirmation step by asking the user for the complete phrase, or by a per-position check stored as a salted hash, **decision in Phase 07**). Retyping proves the user can read the phrase. It does not prove an off-device backup exists. The Security screen says "last confirmed on <date>".
5. Only then `recovery_state = CONFIRMED`. **No encrypted upload is created before that.**
6. Optional later "recovery drill": retype the full phrase to update `last_verified_at`.

### 5. Clean-installation recovery tests (required before this ADR is accepted)
All run on a **fresh data directory with no database, no manifest and no key bundle** unless stated.

| # | Setup | Action | Expected |
|---|---|---|---|
| R-1 | Encrypted objects on a fake provider and on Local Disk. Phrase known. | New install. Connect provider. Enter 24 words. | Files decrypt. Hashes match. |
| R-2 | Same, plus a manifest copy | Restore manifest with the phrase | Catalog structure restored, objects reconcile |
| R-3 | Two generations | Enter newest phrase. Then oldest. | Newest reads all (chain present) or its own. Oldest reads its own. |
| R-4 | Wrong word, wrong order, one word from the BIP-39 list swapped | Enter | Checksum or `C` check fails. Nothing derived. No partial state. |
| R-5 | Phrase from a different PCS installation | Enter | Fingerprint mismatch with the file header. Clear message. |
| R-6 | Tampered envelope header or wrapped DEK | Decrypt | AEAD failure. No plaintext output. |
| R-7 | Phrase with extra spaces, upper case, composed or decomposed Unicode | Enter | Normalizes and works |
| R-8 | Official BIP-39 test vectors for 256-bit entropy (word encoding only) | Run | Match the published vectors |
| R-9 | Own known-answer vectors for `MK`, `C`, subkeys, wrapped DEK | Run on Windows and Android | Identical outputs on all platforms |
| R-10 | Encryption policy `ON` but `recovery_state ≠ CONFIRMED` | Try an encrypted upload | Refused (INV-26) |
| R-11 | Crash between `KEY_GENERATED` and `CONFIRMED` | Restart | State is `KEY_GENERATED`. No encrypted objects exist. The user can restart or cancel. |

### 6. Where non-secret recovery material may live
Bundle and manifest copies (local export, provider copy with consent). Because the phrase recovers `MK` alone, losing every copy of them is not fatal for the newest generation. Uploaded copies never include a passphrase slot by default.

## Alternatives considered
| Option | Verdict |
|---|---|
| Hex or Base32 recovery key | Replaced by your BIP-39 decision |
| Using the BIP-39 seed (PBKDF2-HMAC-SHA512) as the key | Rejected. It is designed for wallets, adds cost, and ties PCS keys to wallet tooling. |
| Using words directly as a key | Forbidden by your instruction |
| Random `MK` with phrase-derived wrapping (A) | Documented in 3.9. Cannot recover from the phrase alone. |
| Passphrase only | Rejected as the only factor |
| Server escrow | Rejected |
| Keys in Telegram unwrapped | Rejected (INV-20) |
| Shamir shares, hardware key slot | Deferred |

## Consequences
- Positive: the 24 words alone recover files on a clean install. No server. Closed label registry. Cross-platform known-answer tests. A clear confirmation gate.
- Negative: the phrase is a long-term root secret, and a leaked phrase exposes that generation. Rotation produces a new phrase. Users may confuse the phrase with a wallet seed.
- Risk: R-07 (key loss), R-30 (phrase mishandling). Mitigated by warnings, confirmation, no copy button, and honest wording.

## Validation
- Tests R-1 to R-11 above, run on Windows (V3) and Android (V3 when a device exists).
- Cross-check HKDF and AES-GCM known-answer vectors from RFC 5869 and the AEAD test suites in the chosen crates.
- Fuzz the envelope and bundle parsers.
- Argon2id benchmark on the lowest-spec Android test device.
- Dependency choice for BIP-39 word encoding (a small audited crate, or an embedded wordlist with our own encoder) is made in Phase 07 and needs your approval before any install.

## Open questions
- Confirmation mechanism details (section 4, point 4).
- Recovery-drill interval default.
- Android Keystore behavior after lock-screen changes (S-06).
- Linux without a keystore: require the passphrase slot to unlock `MK` at start.
