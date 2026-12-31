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
