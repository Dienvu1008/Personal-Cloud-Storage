# M2 Plan: Local Disk Provider

Status: **Conditionally approved. Implementation starts only after you approve the C-3 dependency list** ([dependency-list-c3.md](../02-architecture/dependency-list-c3.md)).

Scope: the Local Disk provider and its required integration with the existing domain, ports and SQLite catalog. Designs: [provider-contract.md](../02-architecture/provider-contract.md), [local-disk-provider.md](../02-architecture/local-disk-provider.md), [data-model.md](../02-architecture/data-model.md) sections 1a and 3a.

Out of scope: Telegram, production encryption, sync, virtual drives, the transfer engine and catalog use cases other than import (M3), logging (M3).

## 1. Sub-checkpoints

Each sub-checkpoint ends with the full gate green: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `arch-lint`, `cargo deny check licenses bans sources`. Each has its own evidence file in `docs/evidence/step6/`. The workspace builds at every step.

| # | Content | Done when |
|---|---|---|
| M2.0 | Approved dependency changes, `deny.toml`, `uuid` feature change, `arch-lint` rule R7 (no async runtime) and the domain allowlist update | Gate green. R7 synthetic tests fail on a runtime crate |
| M2.1 | Domain: NFC names, case policy, comparison keys, collision detection. Migration 0003 with golden test | NFC test set N-1..N-10 passes. Migration tests pass |
| M2.2 | Ports: async provider contract (section 3 of provider-contract.md). Testkit: `block_on`, `FakeProvider`, deterministic ids and clock, generic contract suite | AT-1, AT-3, AT-6, AT-7 pass against `FakeProvider` |
| M2.3 | Local Disk core: locator codec and path safety, bounded worker pool, managed root `put`/`get`/`verify`/`list`/`find_by_marker`, crash-safe temp handling and recovery scan | Contract suite passes on the managed root. L-1..L-14, AT-2, AT-4, AT-5, AT-8 pass |
| M2.4 | Trash, restore, purge with journal, cross-volume fallback, interrupted-operation recovery | T-1..T-16 pass |
| M2.5 | User directory root: reserved namespace, scan, `pcs-application::import` with collisions, idempotent rescan | I-1..I-12 pass. Contract suite passes on the user-directory root |
| M2.6 | Large-file and Android evidence, M2 report | Section 3 criteria met |

## 2. Test cases

### 2.1 NFC and names (C-4)

| ID | Test |
|---|---|
| N-1 | `é` composed (U+00E9) and decomposed (U+0065 U+0301) produce the same stored name and key |
| N-2 | A folder or entry created with a decomposed name is stored as NFC |
| N-3 | Rename to a decomposed name stores NFC |
| N-4 | Lookup with a decomposed query finds an entry created composed, and the reverse |
| N-5 | Creating a sibling whose NFC equals an existing name fails with a collision error and changes nothing |
| N-6 | Case policy insensitive: `Report.pdf` and `report.PDF` collide (reason `CASE`). Sensitive: both allowed. The NFC rule is identical under both policies |
| N-7 | Lower-casing that leaves non-NFC output is normalized again (property test over a generated character set including combining marks) |
| N-8 | Hangul, Devanagari and other combining sequences, plus compatibility characters (`ﬁ` ligature) stay distinct under NFC (NFC is not NFKC) |
| N-9 | Import of two physical files whose names are NFC-equal (Linux: two real files; Windows: NTFS stores both forms as distinct names, tested on Windows) creates one entry and one `NAME_COLLISION` conflict. Both physical files are untouched on disk |
| N-10 | Physical names on disk and `FileAsset.original_name` are byte-for-byte unchanged after import, rename and move of the entry |

### 2.1a Case folding (O-1)

| ID | Test |
|---|---|
| CF-1 | ASCII: `Report.PDF`, `report.pdf`, `REPORT.pdf` produce one key and collide |
| CF-2 | Composed and decomposed: `Café` (U+00E9) and `CAFE\u{301}` produce one key |
| CF-3 | German sharp S: `straße`, `STRASSE`, `strasse` and `STRAẞE` (U+1E9E) produce one key |
| CF-4 | Greek sigma: `ΟΔΟΣ`, `οδοσ` and `οδος` (final ς) produce one key |
| CF-5 | Turkish I, default non-Turkic folding: `I` and `i` collide. `İ` (U+0130) folds to `i\u{307}` and therefore does **not** collide with `i`. `ı` (U+0131) collides with neither `i` nor `I` |
| CF-6 | `to_lowercase` differs from case folding: at least one vendored F mapping (`ß`) where `to_lowercase` would not match, proving the implementation does not use it |
| CF-7 | Vendored data integrity: SHA-256 equals the pinned value, header names version 18.0.0, entry counts C=1501, F=105, S=32, T=2, and `unicode_normalization::UNICODE_VERSION == (18, 0, 0)` |
| CF-8 | Determinism: every C and F mapping in the file is applied exactly as listed. T and S rows are never applied |
| CF-9 | Collision after normalization and folding: creating a sibling that differs only by case or normal form fails and changes nothing. Import of such a file opens `NAME_COLLISION` with the right reason (`NFC` or `CASE`). No overwrite or merge |
| CF-10 | Sensitive policy: `Report.pdf` and `report.pdf` are distinct, NFC still applied |

### 2.2 Provider core (managed root)

| ID | Test |
|---|---|
| L-1 | Put then get round trip: bytes, size and SHA-256 equal |
| L-2 | Put reports `payload_hash` equal to an independent SHA-256 of the source |
| L-3 | Put never overwrites: the same object id twice gives `Collision` |
| L-4 | Get writes only to the caller's temp path. The final path is not created by the provider (INV-09) |
| L-5 | Verify `Size` and `Hash`. A flipped byte in the stored object fails `Hash` verification |
| L-6 | `find_by_marker` returns committed objects only, not `.part` files or sidecar-only leftovers |
| L-7 | Listing paginates with a stable cursor and returns every object once |
| L-8 | Locator validation rejects `..`, absolute paths, drive letters, UNC, backslashes, NUL, empty components and reserved names. Fuzz-style generated inputs never escape the root |
| L-9 | Capabilities are explicit: trash true, resume false, find_by_marker true, max_object_size `None` (unknown) |
| L-10 | Disk full (simulated through a writer failpoint returning `StorageFull`): `InsufficientSpace`, temp removed, no visible object |
| L-11 | Crash after temp write, after fsync, after sidecar, before and after the commit rename (failpoints). A new instance's recovery scan leaves either a complete object or nothing visible |
| L-12 | Bounded memory: the source reader never receives a request larger than the 1 MiB chunk size (instrumented reader) |
| L-13 | Source file shorter or longer than `expected_size`: permanent error, nothing visible |
| L-14 | Concurrent puts of different objects on the pool all succeed and never exceed the worker bound |

### 2.3 Async contract

AT-1 to AT-9 as defined in provider-contract.md section 9.

### 2.4 Trash, restore, purge (C-5)

| ID | Condition | Test |
|---|---|---|
| T-1 | 1, 2 | Trashing a `FileEntry` (catalog) does not call the provider. Asserted with a `FakeProvider` that records calls. Shared physical content remains (catalog-level test of the domain rule. Full use case in M3) |
| T-2 | 2 | Provider `trash` moves only the physical object. The catalog changes only through the caller |
| T-3 | 3 | Trash then restore returns the identical bytes at the original locator |
| T-4 | 3 | Restore recreates missing parent directories |
| T-5 | 3, 9 | Restore onto an occupied path fails with `Collision`. Both files unchanged |
| T-6 | 4 | `purge` cannot be called without a `PurgeConfirmation` (compile-time). With confirmation, the item is gone |
| T-7 | 5 | Purge of a damaged or orphan item requires `ConfirmedIncludingLastCopy` |
| T-8 | 6 | `meta.json` contains the original locator, path, size, hash, time, method and provider id. Restore works from it alone after a provider restart |
| T-9 | 7 | Same-volume trash uses rename: `meta.json` records `method = rename` and an instrumented copy routine is never called. (Checking file identity directly would need an unstable std API on Windows, so it is not used) |
| T-10 | 8 | Cross-volume: a failpoint makes rename return "not same device". Copy-and-verify runs. A hash mismatch (injected) keeps the original and removes the partial copy |
| T-11 | 9 | Interrupted trash at each step (failpoints): recovery follows the table in local-disk-provider.md section 5.5 |
| T-12 | 9 | Missing `meta.json`: item listed as damaged, never purged automatically, restore needs an explicit target |
| T-13 | 9 | Disk full during cross-volume copy: original untouched, partial removed |
| T-14 | 9 | Trash slot already exists: `Collision`, nothing moved |
| T-15 | 10 | A pre-existing user folder named `.pcs-trash` without a PCS ownership file: the provider refuses to write and reports an error. User folder unchanged |
| T-16 | 10 | Scans and listings never show reserved directories |

### 2.5 Import and catalog integration

| ID | Test |
|---|---|
| I-1 | Import of a tree creates folders, assets, storage objects and entries. Counts match the report |
| I-2 | Re-import changes nothing and reports every file as already known (idempotent, unique locator index) |
| I-3 | A file changed after import gives `LOCAL_MODIFIED` on rescan. No catalog field changes |
| I-4 | Symbolic links and junctions are skipped and reported, never followed |
| I-5 | Non-Unicode names (Linux bytes, Windows unpaired surrogates) are skipped and reported, never renamed |
| I-6 | Permission-denied files are reported. The rest of the import continues |
| I-7 | Reserved directories are not imported |
| I-8 | An import interrupted mid-way (failpoint) and restarted completes without duplicates |
| I-9 | Every catalog write for one file happens in one transaction. A failure leaves no partial rows (INV-12) |
| I-10 | No provider call happens inside a database transaction (instrumented store) |
| I-11 | Imported storage objects record `plaintext_hash` = `payload_hash` and `encryption_mode = NONE` (INV-21) |
| I-12 | Physical files are never modified, moved or opened for writing by import (file times and hashes compared before and after) |

## 3. M2 acceptance criteria

| # | Criterion |
|---|---|
| M2-A1 | Gate green on Windows: fmt, clippy `-D warnings`, all tests, `arch-lint` (R1 to R7), `cargo deny check licenses bans sources`, release build |
| M2-A2 | All test cases in section 2 pass, or are explicitly marked platform-limited with a reason |
| M2-A3 | Contract suite passes for `FakeProvider`, the managed root and the user-directory root |
| M2-A4 | Large file: a 4 GiB generated file is put, verified and got with peak working set below 64 MiB, measured outside the process (`PeakWorkingSet64`) |
| M2-A5 | Android arm64: `cargo ndk -t arm64-v8a check --workspace` succeeds. **Reported as a local cross-compile, not CI and not device validation** |
| M2-A6 | Migration 0003: golden v2 database migrates with data preserved, backup verified, rollback on failure |
| M2-A7 | No async runtime anywhere in the graph (R7). `rusqlite` still only in `pcs-infra-sqlite` |
| M2-A8 | Invariants covered: INV-09, INV-11 (purge confirmation types), INV-12, INV-16, INV-21, INV-24, INV-31, and the C-4 and C-5 conditions above |

Phase 01 acceptance criterion 5 (upload, download, rename, move, copy/reference and delete semantics) is **partly** met by M2 at the provider level. The catalog use cases for rename, move, reference copy and logical delete are M3.

## 3a. Decisions applied (M2 design review)

| Item | Decision | Effect on M2 |
|---|---|---|
| O-1 | Case-insensitive default. Deterministic, locale-independent Unicode default case folding, pinned data version | data-model.md section 1b. Tests CF-1..CF-10. No new crate (vendored Unicode data) |
| O-2 | Narrow `pcs-application::import` approved: idempotent, explicit conflicts, ports only, no infrastructure or Flutter dependency, never modifies source files, not a general facade | M2.5 |
| O-3 | Deferred: no new files inside imported or user-managed folders. Writes allowed only in the managed root, staging areas and the provider-managed `.pcs-trash/` | `put` on a user-directory root returns `Unsupported` |
| O-4 | Pause and resume across restarts deferred. Still required: bounded-memory streaming, cancellation before commit, atomic publication, temp cleanup, crash recovery and reconciliation, no blind retry after an unknown outcome, 4 GiB at under 64 MiB peak | Kept in L-tests, AT-4, AT-8 and M2-A4 |
| U-1, U-2 | Not approved | Line-format metadata (`meta.pcs`) instead of JSON. `pcs-testkit::TestDir` instead of `tempfile` |

## 4. Open items (all answered, kept for the record)

| ID | Question | Proposal | Needed before |
|---|---|---|---|
| O-1 | Default case policy for name uniqueness | `Insensitive` (matches Windows and default macOS, and today's behavior). Stored per owner so it can change later with a migration that reports new collisions | M2.1 |
| O-2 | May M2 add the narrow `pcs-application::import` module (import use case only)? | Yes. Import is the required catalog integration. Everything else in `pcs-application` stays M3 | M2.5 |
| O-3 | Writing new user-visible files into a user directory (`put` on a user root) | Defer. M2 writes into user directories only through `.pcs-trash/` and restore | M2.5 |
| O-4 | Resumable transfers for Local Disk | Not in M2 (contract supports it, Local Disk declares `false`) | M2.3 |
