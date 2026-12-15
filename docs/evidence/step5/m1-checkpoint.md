# Evidence: M1 Foundation Stabilization Checkpoint

Machine: Windows 11, Rust 1.98.0 (pinned by `rust-toolchain.toml`), MSVC 19.50. Build directory: optional `CARGO_TARGET_DIR` (see phase-01-status.md section 4). All commands run from the repository root.

## 1. Gate results (final run, after all fixes)

| Command | Exit | Result |
|---|---|---|
| `cargo fmt --all --check` | 0 | No formatting differences |
| `cargo clippy --workspace --all-targets -- -D warnings` | 0 | No warnings |
| `cargo test --workspace` | 0 | **44 passed, 0 failed** |
| `cargo run -q -p arch-lint` | 0 | `arch-lint: OK (all dependency-boundary and source rules pass)` |
| `cargo build --workspace --release` | 0 | Built |

Test breakdown:

| Suite | Tests |
|---|---|
| `pcs-domain` unit tests | 18 |
| `pcs-infra-sqlite` `tests/repositories.rs` | 12 |
| `pcs-infra-sqlite` `tests/migrations.rs` | 7 |
| `arch-lint` `tests/rules.rs` | 7 |
| **Total** | **44** |

## 2. What the tests cover (M1 scope)

| Area | Tests |
|---|---|
| Transfer state model | Happy path needs every step. Upload cannot complete without provider confirmation (INV-07). G-1: an in-flight upload cannot be rescheduled or failed before reconciliation. Reconcile found, absent, duplicate. Cancel of an in-flight upload reconciles first (G-5). Backoff and exhaustion (G-6). Pause vs suspend independence (G-7). Model-based walk: 300 random sequences of up to 120 events, the validity predicate holds after every accepted event, and no completed upload lacks confirmation |
| Domain invariants | Names, hashes, secrets never printed, folder cycle check, storage object never verified by an upload response alone, never downgraded, recovery state machine (no encrypted upload before `CONFIRMED`) |
| Schema invariants | `storage_objects` and `file_assets` have no folder or entry columns (INV-31). Foreign keys enforced. Sibling-name uniqueness among live entries. Unique intent marker. Encrypted object without key material rejected. One active job per idempotency key. Guards G-1 and G-4 enforced by `CHECK` constraints in the database as well as in the domain |
| Unit of work | A failed write leaves no partial change (INV-12) |
| Pagination | Keyset walk returns every entry once, in order |
| Key metadata | Nonce ledger claims each (key, nonce) once. Recovery status persists |
| Snapshot | Restore requires an empty catalog. Round trip is exact |
| Migrations | Released migrations are immutable (checksums pinned). Golden v1 database migrates to v2 with data preserved and a verified pre-migration backup. A failing migration rolls back and leaves no partial schema. A corrupted database is restored from the backup and the damaged file is kept. An edited applied migration is detected. A newer database is refused. Online backup is verified and never overwrites |
| Boundaries | The real workspace passes. Deliberate violations fail: domain to `rusqlite`, application reaching infrastructure transitively, ports to infrastructure, `rusqlite` outside the SQLite crate, any Telegram or TDLib crate. Dev dependencies do not count as layering edges |

## 3. Source integrity review

| Check | Result |
|---|---|
| Files previously damaged by PowerShell replacements (`pcs-ports/src/crypto.rs`, `pcs-ports/src/provider.rs`) | Read in full. Every struct header and impl block intact. Compiles and lint-clean |
| Region patched by script in `pcs-domain/src/transfer.rs` (transient and rate-limited arm, removed helper, removed unreachable arm) | Read in full. Logic matches ADR-0011. Covered by `retry_backoff_and_exhaustion` and the model-based test |
| Test files edited by script (`repositories.rs` import line, `migrations.rs` filter and pinned checksums) | Read. Correct |
| `cargo fmt` rewrite | Snapshot taken before. 23 files reformatted. 16 are whitespace-only. The other 7 differ only in `{`, `}` and `;` (rustfmt wrapping long match arms and closures in blocks, removing a redundant block, adding `;` after `continue`). No identifier, literal or operator changed. Compiles and all tests pass afterwards |
| `cargo clippy --fix` (sqlite tests only) | Snapshot taken before. Exactly the 9 lines flagged by `needless_question_mark` changed (`Ok(x?)` to `x`) |
| Stubs | Rewritten in full with an explicit status comment. A scan found 54 declared-but-unused dependencies. Removed: every external crate in the stub crates, and `serde_json` and `tracing` in `pcs-infra-sqlite`. Kept on purpose: the internal layering edges of the stubs (for example `pcs-application` to `pcs-domain` and `pcs-ports`), so `arch-lint` checks the intended graph. `arch-lint`'s own `serde_json` was a false positive of the scan (its code was written afterwards) |
| Bug found and fixed | `arch-lint` `Graph::name` had a lifetime error (caught by clippy before any test ran) |

## 4. Secrets, artifacts and ignore rules

| Check | Result |
|---|---|
| Secret-pattern scan of all 52 files to be committed (API hash patterns, private keys, bot-token shape, password literals, phone-number shape) | No matches |
| Source or documentation files that Git would ignore | None |
| Artifact paths that must be ignored (`target/`, `*.rs.bk`, `*.db`, migration backups, `*.damaged`, `*.part`, `*.log`, `*.dpapi`, `.env.local`, `/data/`, `*.pdb`) | All ignored |
| Source paths that must stay tracked (`src/cache/`, `src/data/`, `native/tdlib/`, `Cargo.lock`) | All tracked. The previous `.gitignore` would have ignored any `cache/` or `data/` source directory. Now anchored to the root |
| Build output inside the repository | None (`./target` does not exist) |
| `.gitattributes` effect on committed files | Measured with a throwaway index: no committed file changes except the three documents edited on purpose |
| Machine-specific paths in repository configuration | None. `D:\dev\pcs-target` appears only in documentation |

## 5. Toolchain and environment

| Check | Result |
|---|---|
| Components installed by this work | None. All 1.98.0 components predate this project session |
| Global or user `PATH`, environment variables | Unchanged |
| New external crates compiled | `uuid`, `serde`, `thiserror`, `zeroize`, `rusqlite` (+ `libsqlite3-sys`), `serde_json`, `tempfile` (dev). Further crates are declared as pinned workspace versions but not compiled until used (ADR-0018 C-3) |

## 6. Not verified in M1
Android build, any provider, transfer engine, cryptography, manifest, Flutter, performance. These belong to M2 to M6.
