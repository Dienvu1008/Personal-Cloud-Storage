# Evidence: S-05b SQLCipher on Windows (partial, not a production approval)

**SQLCipher is NOT validated for production.** This records a Windows-only technical spike. The required tests are listed in section 5. Nothing here changes the Phase 01 baseline, which is plain bundled SQLite through `rusqlite` (ADR-0005).

Source: `spikes/s05b-sqlcipher-windows/`. Build: `rusqlite =0.44.0` with `bundled-sqlcipher` (cipher) or `bundled` (plain), OpenSSL 3.6.5 from the approved vcpkg (`OPENSSL_DIR=D:\dev\vcpkg\installed\x64-windows-static-md`, `OPENSSL_STATIC=1`). Release builds. One run per cell, no repetition, so differences under about 20 percent are noise. A fixed **test** key was used.

## 1. Build findings

| # | Finding |
|---|---|
| B-1 | With vcpkg OpenSSL available, `bundled-sqlcipher` **compiles**. The earlier S-05a failure (missing `OPENSSL_DIR`) is resolved by I-04. |
| B-2 | The first **link failed** with 27 unresolved imports. Static OpenSSL on Windows needs `crypt32`, `advapi32`, `user32` and `ws2_32`. I added them with `#[link(name = ...)]`. A production build script must add them. |
| B-3 | The cipher build reports `SQLCipher 4.21.0 community` on SQLite **3.54.1**. The plain `bundled` build uses SQLite **3.55.0**. The two differ by one SQLite minor version. |
| B-4 | SQLCipher writes error lines to **stderr** on a wrong key (`sqlcipher_page_cipher: hmac check failed ...`). No secret was in those lines, but this logging must be routed or silenced and covered by the log-redaction test (INV-14). |
| B-5 | A static OpenSSL link adds OpenSSL (Apache-2.0) and SQLCipher (BSD-style, attribution required) to the notices. |

## 2. Performance, plain vs SQLCipher (Windows, release)

| Rows | Variant | Insert | FTS5 build | integrity_check | DB size | Reopen + first query | Keyset page p50 / p95 | FTS5 p50 / p95 |
|---|---|---|---|---|---|---|---|---|
| 10K | plain | 0.06 s | 0.02 s | 0.02 s | 2.2 MiB | 1.4 ms | 0.055 / 0.077 ms | 0.37 / 0.70 ms |
| 10K | SQLCipher | 0.07 s | 0.02 s | 0.02 s | 2.2 MiB | 1.9 ms | 0.053 / 0.109 ms | 0.36 / 1.21 ms |
| 100K | plain | 0.76 s | 0.16 s | 0.19 s | 21.5 MiB | 1.2 ms | 0.051 / 0.086 ms | 2.62 / 4.04 ms |
| 100K | SQLCipher | 0.86 s | 0.22 s | 0.30 s | 22.2 MiB | 1.9 ms | 0.084 / 0.226 ms | 2.19 / 3.58 ms |
| 500K | plain | 3.17 s | 0.97 s | 0.95 s | 108.3 MiB | 1.8 ms | 0.061 / 0.105 ms | 13.65 / 16.47 ms |
| 500K | SQLCipher | 3.34 s | 1.29 s | 1.50 s | 111.5 MiB | 3.3 ms | 0.085 / 0.168 ms | 20.55 / 28.10 ms |

Reading: overhead is visible at 500K (FTS5 about 1.5x slower, integrity check about 1.6x, size +3 percent). Every number is far inside the spec targets (folder open under 200 ms, search under 500 ms). FTS5 works inside the encrypted database.

## 3. Encryption behavior checks (all rows sizes)

| Check | Result |
|---|---|
| Header of the encrypted file is not the plain `SQLite format 3` magic | Pass |
| Wrong key rejected | Pass (query fails) |
| Missing key rejected | Pass (query fails) |
| Online backup API (`rusqlite` `backup`) of an encrypted database | Pass. 0.04 s at 10K, 0.49 s at 100K, 1.31 s at 500K. The copy's header is not plain and reopens with the same key |
| `VACUUM INTO` from an encrypted database | Output header is not plain (encrypted) in this build. This answers the open question in ADR-0005 for this version only. Not confirmed that it uses the same key and parameters. |
| Plain to encrypted migration with `sqlcipher_export` | Pass. 0.10 s, 0.09 s and 0.33 s for 10K, 100K and 500K (simple two-column table, not the real schema) |
| `PRAGMA rekey` | Pass. 0.04 s, 0.25 s, 1.30 s. Database readable afterward |

## 4. What this does and does not show
- It shows SQLCipher 4.21.0 builds with the approved OpenSSL on Windows with `rusqlite`, runs the benchmark schema including FTS5, and behaves correctly on key errors, backup, export and rekey.
- It does **not** show readiness for production. It is Windows only, single run, no concurrency, no crash tests and no Android.

## 5. Required before SQLCipher can be called production-ready (proposed list, for your approval)

| # | Test | State |
|---|---|---|
| Q-1 | Build and run on Android arm64 and x86_64 on a physical device (needs OpenSSL for Android, outside the approved installs, or a CI route) | Not done |
| Q-2 | WAL with a keyed writer plus keyed read pool: every connection applies the key, concurrent read and write | Not done |
| Q-3 | Crash-kill tests during writes and during migration on an encrypted database | Not done |
| Q-4 | Migration plain to encrypted on the real Phase 01 schema, with backup-before-migrate and restore | Not done |
| Q-5 | Key retrieval from the OS keystore, key-loss behavior, wrong-key user experience | Not done |
| Q-6 | SQLCipher stderr logging routed and redacted (INV-14) | Not done |
| Q-7 | Repeat the benchmark at least 5 times per cell on a quiet machine, with the real schema and joins at 100K and 500K | Not done |
| Q-8 | Clean-checkout CI build on Windows (reproducible OpenSSL source, link libraries in a build script) | Not done |
| Q-9 | Third-party notices (SQLCipher, OpenSSL) in the product and CI notice check | Not done |
| Q-10 | Decision on the SQLite version difference (3.54.1 in the cipher build vs 3.55.0) and update policy | Not done |
| Q-11 | Confirm `VACUUM INTO` and backup preserve the key and KDF parameters (open the copy on another machine) | Not done |

## 6. Consequence for ADR-0006
The leaning toward SQLCipher Community Edition is supported by the Windows build and performance evidence. It is **not yet a decision**. ADR-0006 stays Proposed until Q-1 to Q-11 pass and you approve.
