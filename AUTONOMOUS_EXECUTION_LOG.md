# Autonomous Execution Log

Newest entries at the bottom. Each entry: what was done, the evidence, and what is still open.

## Stage 0: baseline
- `git status` clean. Branch `main` equals `origin/main`, both at `84c7208` (M3.6). `git fetch` brought nothing new.
- Tools present: rustc 1.98.0, Flutter 3.47.2, Dart 3.13.2, `gh` 2.106.1.
- Workspace size: `pcs-application` 4.2K lines, `pcs-domain` 2.6K, `pcs-infra-localdisk` 6.3K, `pcs-infra-sqlite` 2.2K, `pcs-ports` 1.0K, `pcs-testkit` 1.6K, `pcs-integration-tests` 5.8K, `pcs-core-api` 0.2K, `pcs-infra-crypto` 4 lines (a stub). The crypto crate and the Flutter app do not exist yet, so M4 and M5 start from nothing.
- Created the four tracking documents.

## Stage 1, M3.7a: path safety (H-1) and rollback (H-3)
- Wrote `crates/pcs-infra-localdisk/tests/path_safety.rs` first. All four scenarios failed on the M3.6 code: parent directories replaced by junctions were followed for `get`, and `trash` wrote a file **outside the root** when `.pcs-trash` was a junction (F-1 confirmed, high severity).
- Added `cap-std`, `cap-fs-ext`, `same-file` (AD-1). `winx` needs `Apache-2.0 WITH LLVM-exception`, added to `deny.toml`.
- New `sandbox.rs`: one directory handle per root, relative no-follow walk, identity from handles. `provider.rs`, `trash.rs`, `scan.rs`, `files.rs` converted. One regression found by the existing suite and fixed: a file with a read-deny ACL was no longer classified as a file (cap-std opens the file for `symlink_metadata`); the entry metadata from the directory enumeration is used instead.
- Mutation checks: three deliberate breaks, three caught. Two of my own first tests were too weak (the hook failed the step anyway; a junction cannot be followed by cap-std) and were rewritten.
- Gate: 296 passed, 0 failed, 7 ignored. Evidence: `docs/evidence/step8/m3.7a-path-safety-and-rollback.md`.
- Open: Unix behaviour compiled for Android only, never run.

## Stage 1, M3.7b: pool (H-4), download recovery (H-2), process kill (H-5)
- Pool: three real defects reproduced and fixed (threads that failed to start were ignored and the pool then hung forever; a panicking job killed its worker; the waiter list grew without bound). One new test hangs by design under mutation, so CI needs job timeouts.
- Download recovery: F-2 confirmed. A crash after publication made the next start fail the job with `TARGET_EXISTS` and a conflict on the engine's own correct file. New `AdoptPublished` event, adopted only if size and SHA-256 match and the job had reached `Verifying`.
- Process-kill harness: the test binary re-executes itself as a child, stops at a failpoint, the parent kills it and reopens the real SQLite and Local Disk files. 8 upload kill points, 3 download, 5 physical, 1 chained reconcile. All pass. Not power-loss testing.
- Gate: 310 passed, 0 failed, 7 ignored. Evidence: `docs/evidence/step8/m3.7b-pool-download-recovery-process-kill.md`.

## Stage 1, M3.7c: other review items (H-6) and exit
- Probed the remaining M3 items. Written first and passing: last-valid-copy under a real race (mutation caught), damaged catalog file refused and untouched, seven damaged sidecar forms never hide or lose the object, 40,000 mutated inputs through the metadata parser without a panic. No new production defect found.
- M3.7 exit: F-1, F-2, F-3, F-4 fixed. Gate 314 passed, 0 failed, 7 ignored. Android cross-compile of the whole workspace exit 0.
- Evidence: `docs/evidence/step8/m3.7c-review-items.md`.

## Stage 2, M3.8: performance (P-1, P-2)
- Profile with every part timed alone: 65% of a first import and 86% of a fast rescan was transaction commit (one fsync per file). Scan, queries and lock waits were under 10%.
- Fix: relaxed commit (`Store::write_rederivable`) for the importer only, and one directory walk per read in the Local Disk provider. 100,000 files, the M3.6 test: first import 292 -> 147 s, fast rescan 129 -> 10.5 s, deep rescan 670 -> 86 s. Per-file cost is flat from 10,000 to 80,000 files.
- The M3.6 superlinear fall was not reproduced with the same code. Not proven why.
- 500,000 files: not completed. The run sat for more than 80 minutes in the phase that reads every file once (about 340 reads per second, cold small files, database untouched).

## Stage 3, M4a: cryptographic core
- Implemented in `pcs-infra-crypto`: BIP-39 phrase (official word list vendored and pinned by SHA-256), HKDF key derivation, AES-256-GCM wrapping with ledger-claimed nonces, the `PCSE` streaming envelope, `KeyService` and `PayloadCipher`. 23 tests. Vectors cross-checked with independent implementations (Python `hmac` and `hashlib`, OpenSSL through Node). Tamper tests flip every header byte and truncate at every length.
- Mutations: 5 detected, 1 redundancy (last-segment flag and declared size protect against the same cut) documented. One mutation caused an infinite loop and was dropped.
- Not wired into the engine, catalog or application. See `docs/evidence/step8/m4a-crypto-core.md`.

## Stage 5, M6 start: CI
- First CI run on GitHub: lint, Android cross-compile and Windows tests green. Ubuntu and macOS failed: a leftover scratch test that ran `cmd` (fixed: Windows-only real test). Second run: Ubuntu green, **including the Unix symlink path-safety tests and the process-kill tests, the first time they ran on any system but the author's Windows machine**. macOS failed three import tests because APFS treats names that differ only by Unicode normalization or case as one name: the tests now say so and return when the file system cannot hold their premise.
- Dependabot opened pull requests immediately after the workflow files were pushed. They fail CI (exact-pinned dependencies) and are not merged.
