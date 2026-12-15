# ADR-0006: SQLite at-rest protection (comparison, not locked)

Status: Proposed. **The choice is not locked.** You confirmed: keep this ADR Proposed and run the S-05 spike before choosing SQLCipher Community Edition or another approach. S-05a is done. `rusqlite` is the approved Phase 01 baseline (ADR-0005). OpenSSL is now available through the approved vcpkg install (I-04). **S-05b Windows results are recorded separately** in `docs/evidence/step4/`. **SQLCipher is not validated and must not be called production-ready** until the required tests pass on Windows and Android and you approve.
Locked decisions touched: LD-11 (SQLite), spec §15 (protect local data), INV-14, INV-20

## Context
The catalog holds file names, folder structure, tags, hashes, remote locators and key metadata. This is private, even when file content is encrypted. You asked for a comparison of SQLCipher, OS-level protection and field-level encryption across compatibility, performance, operational complexity and commercial licensing.

Threat focus: T-01 (offline access to a stolen or copied device or backup), T-02 (other local process or user). Out of scope: root or admin malware and a compromised OS.

## Options

| | A. SQLCipher Community Edition | B. OS-level protection only | C. Field-level encryption in the app | D. SQLite3 Multiple Ciphers | E. SQLCipher Commercial |
|---|---|---|---|---|---|
| What it protects | The whole database file, including indexes, FTS and journal/WAL | Everything on disk while the OS is locked or powered off (BitLocker, FileVault, Android file-based encryption, iOS Data Protection) | Chosen columns only | Whole database file | Same as A |
| Protects against copied DB file | Yes | No. A copied file from a running, unlocked session is plaintext | Only encrypted columns | Yes | Yes |
| Protects against other local user or process | Yes (key needed) | Weak: same logged-in user can read | Partly | Yes | Yes |
| Search and index impact | None. FTS5 and indexes work normally inside the encrypted file (FTS5 build flag to verify) | None | Encrypted columns cannot be searched, sorted or indexed without blind indexes (HMAC). High complexity. | None | None |
| Rust integration | `rusqlite` features `bundled-sqlcipher`, `bundled-sqlcipher-vendored-openssl` [verified] | Plain `rusqlite bundled` | Application code | No first-class `rusqlite` feature known [UNVERIFIED]. Custom build. | As A with a commercial build |
| Crypto library | OpenSSL (Windows, Android, Linux), CommonCrypto (Apple) [UNVERIFIED for the Rust build routes] | – | `aes-gcm` | Built in | OpenSSL or others |
| Cross-platform build | Needs OpenSSL on Windows and Android. Vendored build needs Perl, NASM optional. Moderate. | Trivial | Trivial | Uncertain | As A |
| Performance | Page-level AES. Overhead must be **measured**. I have no verified number. | None | Per-field cost | Measure | As A |
| Operational complexity | Key management, key-in-keystore, backup tooling must handle encrypted files, no plain `sqlite3` CLI debugging | None | High: per-field key handling, schema complexity | Medium | As A |
| Commercial licensing | BSD-style license. Allowed in closed-source commercial software. Requires the copyright notice and license text in a user-accessible place (About or Licenses screen). Name "SQLCipher" is a trademark of Zetetic. [Verified from zetetic.net] OpenSSL license terms also apply [UNVERIFIED]. | None | None | MIT-style [UNVERIFIED] | Paid. Support. Terms [UNVERIFIED]. |
| Maintenance risk | Mature, vendor-maintained | n/a | Our code | Community project | Vendor |
| Residual risk | Key in the OS keystore is as strong as the keystore | Large on desktop Windows without BitLocker, and for backups | Metadata (names, structure) still exposed if not encrypted | As A | As A |

## Analysis

- **B alone** is the cheapest and fits "local data protection" for a locked or powered-off device. It does not protect the catalog from a copied database, a cloud-synced profile folder, a backup, or another process under the same user. For a product whose catalog reveals every file name, this is a real gap, but the severity depends on the user's threat model.
- **C alone** protects a few columns and leaves structure, sizes, dates and hashes visible. Search over encrypted columns is impractical, which conflicts with the spec's search requirements (FR-SRC-01). It is suitable only for narrow values such as free-text notes, if they ever exist.
- **A** gives whole-file protection with unchanged SQL, FTS and indexes. The cost is the build route (OpenSSL) and a measured performance overhead.
- **D** is attractive technically but its Rust integration is unproven here.
- **E** adds support and a commercial license but costs money, and does not change the technical picture.

## Leaning (not a decision, and not approved)

**A on top of B**, with a random 256-bit database key held in the OS keystore, passed as a raw key (`PRAGMA key = "x'<64 hex>'"`) so no password KDF cost is paid on open, and no field-level encryption in the MVP. **Fallback**: B only, with the residual risk written into the security documentation, if S-05 shows unacceptable build complexity or overhead on Android.

This leaning is not approved. It becomes a decision after:
1. S-05 produces measurements on Windows and Android: build steps, binary size increase, FTS5 availability, open time, 10K and 100K row query and insert timings against plain SQLite.
2. You review the comparison.

## Consequences by choice
- If A: The backup API and manifests still work. Debugging needs the key. Database export files are encrypted. A licenses screen is required (it is also needed for other dependencies). Key loss means catalog loss, but the manifest (ADR-0009) and the recovery key (ADR-0010) cover that.
- If B: Document that the catalog is as protected as the OS disk. Offer an optional "encrypted catalog export" through the manifest.

## S-05a result (done, no installation needed)
Evidence: [S-05a results](../evidence/step3/s05a-sqlite-access-results.md).
- Both `rusqlite` and `sqlx` build for Windows and Android arm64 with plain bundled SQLite and FTS5.
- SQLCipher builds fail on this machine for one reason: no OpenSSL development files (`OPENSSL_DIR`), and no native Perl for the vendored route. The failure is identical for both libraries.
- That blocker is solved by the OpenSSL package from vcpkg (item I-04), which is not yet approved.

## Evaluation criteria for S-05b (what the spike must report before the choice)
| Criterion | What is measured or checked |
|---|---|
| Build compatibility | Windows MSVC and Android (arm64-v8a, x86_64) builds of SQLCipher with the chosen access library. OpenSSL source (vcpkg, vendored). Build steps that CI must reproduce. Linux, macOS and iOS are checked in CI later (CommonCrypto on Apple [UNVERIFIED]). |
| Performance | The S-05a benchmark repeated with SQLCipher at 10K, 100K and 500K rows: open, keyset page, FTS5, bulk insert, `integrity_check`. Overhead relative to plain SQLite. Memory. |
| Maintenance | SQLCipher release cadence, security advisory history, how it tracks upstream SQLite versions, who maintains the Rust bindings. |
| Licensing | SQLCipher Community Edition BSD-style terms and attribution text, OpenSSL license, trademark rule on the name. Commercial Edition terms if considered. A third-party notices screen is required. |
| Database migration | (1) Plain to encrypted conversion for a user who enables protection later (`sqlcipher_export` or a copy through the manifest). (2) Encrypted to encrypted when SQLCipher changes its default KDF settings or page size between major versions (`cipher_migrate` and compatibility settings). (3) Our own schema migrations on an encrypted database, including the backup-before-migrate step. |
| Backup | Online backup of an encrypted database stays encrypted with the same key. Restore on another device with the same key. Behavior of `VACUUM INTO` on an encrypted database [UNVERIFIED]. Backups must not silently produce plaintext copies. |
| Recovery | What happens on wrong key, lost keystore entry, corrupted header or partial page failure. Whether the manifest can rebuild a catalog without the database key (it must, ADR-0009). Key rotation (`PRAGMA rekey`) cost at 100K and 500K rows. Behavior if the OS keystore entry is lost while the database file is intact. |
| Operations | Debug and support story without a `sqlite3` CLI that has the key. Crash safety with WAL and encryption. FTS5 availability and index encryption. |
| Fallback | The fallback in this ADR (OS-level only) with its documented residual risk, so the choice is never forced. |

## S-05b Windows result (done, partial)
Evidence: [S-05b results](../evidence/step4/s05b-sqlcipher-windows-results.md). SQLCipher 4.21.0 community builds on Windows with the approved OpenSSL 3.6.5 through `rusqlite` `bundled-sqlcipher`. FTS5, backup API, `VACUUM INTO`, `sqlcipher_export`, `rekey`, and wrong-key rejection all behaved correctly. Overhead at 500K rows is about 1.5x on FTS5 and 1.6x on `integrity_check`, all far inside the spec targets. **Required tests Q-1 to Q-11 are open (Android, concurrency, crash, migration on the real schema, logging, repeatability, CI, notices). SQLCipher is not production-ready and the choice is not made.**

## Validation
S-05 benchmark plan:
- Same schema and generated data. Plain SQLite vs SQLCipher on Windows (MSVC) and on a physical or emulated Android device.
- Operations: cold open, folder listing by keyset (page 100), FTS5 query, bulk insert of 100K rows in batches, `integrity_check`.
- Record: build time, library size, memory, timings, pass/fail of FTS5 and backup API.
- Acceptance: the spec's targets (open folder < 200 ms, search < 500 ms at 100K) hold with margin in the SQLCipher build.

## Open questions
- OpenSSL licensing text and attribution in the third-party notices (R-19).
- Whether Linux without a Secret Service can hold the database key (security-model §11).
