# Evidence: M4a Cryptographic Core (C-1, C-2 partly, C-6 partly)
`pcs-infra-crypto` was a stub. It now implements the `KeyService` and `PayloadCipher` ports of ADR-0010. **This is the library layer only.** Nothing in the engine, the catalog or the application calls it yet, no encrypted upload exists, and no platform keystore adapter exists. See section 6 for everything that is not done.
## 1. What is implemented
| Part | Module | Behaviour |
|---|---|---|
| Recovery phrase | `bip39.rs` | 24 words encode 32 bytes of CSPRNG entropy (BIP-39 encoding only, no seed, no passphrase). The official word list is vendored in `data/` and pinned by SHA-256 `2f5eed53...dbda` (checked in a test). Typing is forgiving about case and spaces, strict about everything else. Errors name a position, never a word |
| Key derivation | `keys.rs` | HKDF-SHA256, salt `PCS-RK-SALT-v1`, labels `pcs/v1/recovery-kek` and `pcs/v1/fingerprint`, `info = label 0x00 key_id`. The entropy is never a key. Secrets are wiped on drop and print as `[REDACTED]` |
| Wrapping | `wrap.rs` | AES-256-GCM wrap of random per-file data keys, AAD `pcs/v1/dek 0x00 key_id asset_id asset_version envelope_version scheme_version`. Wrap nonces are claimed in the durable ledger **before** use, retried on collision, at most 8 tries. The chain (older KEK under the newer one) uses `pcs/v1/chain` and both key ids |
| Envelope | `envelope.rs` | `PCSE` format: authenticated 135-byte header, an encrypted metadata block (name, type, size, hash), then 1 MiB AES-GCM segments. The nonce is `prefix(7) counter(4) flag(1)`, the flag marks the last segment, and the whole header is the AAD of every segment. Streaming, two segment buffers in memory. Segment size is validated (4 KiB to 16 MiB) |
| Service | `service.rs` | `create_generation`, `rotate` (new phrase, chain entry, nothing re-encrypted), `unlock` (phrase plus chain, newest first), `rewrap_dek` (catalog copy), `encrypt`, `decrypt`, `read_header` (needs no key). Keys live in the injected `DeviceKeyStore`, randomness comes from an injected `RandomSource`, and a failing source fails the call |
New dependencies (autonomous decision AD-2, ADR-0010 and the C-3 list had reserved them for M4): `aes-gcm` 0.11.1, `hkdf` 0.13.0, `getrandom` 0.4.4 (RustCrypto, MIT or Apache-2.0). No algorithm of our own.
## 2. Independent checks of the test vectors
The vectors in the tests were not produced by the code under test:
| Vector | Independent source |
|---|---|
| BIP-39: entropy of zeros, of `ff`, `7f`, `80` and a counting sequence, with their 24 words | the BIP-39 and Trezor vectors, and a separate implementation in Python (`hashlib`) that read the same vendored word list |
| HKDF: RFC 5869 test case 1 | the RFC, and the same case run through the Python reference |
| The fixed `RKEK` and fingerprint for entropy `0x11 * 32` and key id `0x01 * 16` | Python `hmac` and `hashlib` (the script also asserts RFC 5869 case 1 first) |
| AES-256-GCM, GCM specification test case 16 (ciphertext and tag) | OpenSSL through Node.js (`crypto.createCipheriv`) |
## 3. Tests (23 in the crate)
`K-1` generation (distinct ids, fingerprints and entropy, failing random source and failing key store store nothing), `K-2` wrap (round trip, every part of the binding, every flipped bit of nonce and ciphertext), `K-3` nonces (claimed before use, collision retried, bounded, a failing ledger or random source fails the wrap, 5,000 wraps without a repeat), `K-4` envelope (eight sizes from empty to 100 KB, hash of the stored bytes, header readable without a key, **tampering**: a bit flipped at every position of the header and at about every 61st byte after it, truncation at **every** length, one extra byte, two segments swapped, one repeated, one dropped, a header of another envelope, wrong and missing keys; in all cases decryption fails, and what was released is a whole number of authenticated segments and a prefix of the real plaintext), `K-5` rotation (old objects still read, a clean install with the newest phrase and the chain reads everything, without the chain old objects stay locked, the old phrase alone reads old objects only, rewrap bound to asset and version), `K-6` wrong phrases, `K-7` damaged key metadata (every byte of a chain entry and of a catalog wrapped key; header parser against 50,000 random inputs), `K-8` clean-install recovery from the words and the stored object alone, mistyped phrase, `K-9` secret canary (key, entropy, phrase and plaintext never appear in a `Debug` or error string), `K-10` BIP-39 vectors.
## 4. Do the tests detect faults
Changes made on purpose to `envelope.rs` and `wrap.rs` and reverted:
| Change | Result |
|---|---|
| Segments not bound to the header (AAD empty), on both sides | detected by the tamper test |
| The counter left out of the nonce, on both sides | detected by the tamper test |
| Nonces not really claimed in the ledger | detected (`k3`) |
| The wrapped key not bound to the asset | detected (`k2`) |
| No last-segment flag **and** no declared-size check | detected by the tamper test |
| Only one of those two removed | **not detectable by design**: the last-segment flag and the declared size each stop a cut at a segment boundary, so removing one leaves the other. This redundancy is intended |
One mutation (the last flag never set in the encryption loop) produced an infinite loop and had to be abandoned by time-out. It is not a case a test needs to cover.
## 5. Gate
`cargo fmt --check` 0, `clippy -D warnings` 0, `cargo test --workspace` **337 passed, 0 failed, 12 ignored**, `arch-lint` OK, `cargo deny` licenses, bans, sources and advisories ok, release build ok.
## 6. Not done (M4 is not complete)
- **Not wired:** the transfer engine does not encrypt, the catalog does not store `key_generations` or `key_chain` through this service, nothing enforces `recovery_state = CONFIRMED` before an encrypted upload (INV-26) outside the domain type, and no UI exists. Encryption stays off, as the ADR requires.
- **No platform keystore adapters** (Windows DPAPI or Credential Locker, Android Keystore). Only the `DeviceKeyStore` port and in-memory test stores exist.
- **SQLite at-rest protection (C-4) is undecided.** SQLCipher built on Windows in the S-05b spike only; Android and the other platforms were never built, and a build needs OpenSSL. Decision pending evidence.
- **Recovery manifest (C-5) is not implemented.**
- **Fuzzing:** the header parser and the phrase parser have deterministic random-input tests. No coverage-guided fuzzer was run.
- **Zeroization** covers the types of this crate. Copies made by the operating system, the allocator or the standard library (a moved `Vec`, swap, crash dumps) are not controlled.
- **Timing side channels** are those of the RustCrypto implementations. The AES implementation in use needs hardware AES support to be constant time on a given CPU. No timing measurement was made.
- No review by an independent cryptographer took place.
