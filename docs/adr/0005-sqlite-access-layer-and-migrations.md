# ADR-0005: SQLite access layer (rusqlite) and migrations

Status: Proposed
Locked decisions touched: LD-11 (SQLite), spec §5 ("SQLx or equivalent"), INV-13, INV-30 (proposed)

## Context
The spec says "SQLx or equivalent". Facts gathered:
- `sqlx-sqlite` 0.9.1 exposes the features `bundled` and `unbundled` among others. It has **no SQLCipher feature** [crates.io feature list, verified].
- `rusqlite` 0.44.0 has `bundled`, `sqlcipher`, `bundled-sqlcipher`, `bundled-sqlcipher-vendored-openssl` and `backup` [verified].
- SQLite allows one writer at a time. An async pool does not add write parallelism.
- `sqlx` compile-time query checking needs a database or offline metadata at build time, which complicates cross-compilation for mobile.

## Decision
1. Use `rusqlite` (candidate 0.44.0, `libsqlite3-sys` 0.41.0).
2. One **writer thread** owns the single read-write connection. Commands arrive over a bounded channel and run as short transactions. Results return through oneshot channels. This implements INV-30 (writes only through the repository layer, one writer).
3. A **reader pool** (N read-only connections) in WAL mode serves queries.
4. `PRAGMA foreign_keys = ON`, `journal_mode = WAL`, `synchronous = FULL` (reconsider after benchmarking), `busy_timeout`, and a verified check of these at open.
5. **Migrations**: numbered, forward-only `.sql` files embedded in the binary, applied by a small in-house runner that records version and checksum in `schema_migrations`. Before applying any migration, take a backup using the SQLite backup API (`backup` feature) and verify it. A migration failure restores the backup. Each migration has a golden-database test (INV-13, rule 10).
6. **Pagination**: keyset pagination, never `OFFSET` on large tables.
7. **FTS5**: an external-content FTS5 table over name, extension and tag names, maintained by triggers or by the writer. The FTS5 availability in the chosen SQLite or SQLCipher build is verified in S-05.
8. Async bridging: repositories expose async methods that send a command to the writer or run a read on `spawn_blocking`.

## Alternatives considered
| Option | Pros | Cons |
|---|---|---|
| `sqlx` with `unbundled` against a system SQLCipher | Async API, migrations | Needs a system SQLCipher on every platform including mobile. Compile-time macros need offline data. Packaging burden. |
| `sqlx` plus plain SQLite and OS-level protection only | Simplest with sqlx | Decides ADR-0006 by tooling rather than by security analysis |
| `diesel`, `sea-orm` | Higher-level | Extra abstraction, SQLCipher support unclear, migration control weaker |
| `refinery` for migrations | Existing tool | Less control over backup-before-migrate. Can still be adopted if it supports it. |

## Consequences
- Positive: Keeps ADR-0006 open. Direct control of pragmas, backup and the encrypted-database build. Simple concurrency model.
- Negative: Hand-written async bridge. No compile-time SQL checking. Mitigated by repository integration tests against a real database.

## Validation
S-05: build with plain SQLite and with `bundled-sqlcipher` on Windows and Android. Run the repository contract tests and the 10K and 100K benchmarks. Verify FTS5, backup API, and WAL on both.

## Open questions
None blocking. If S-05 shows that `bundled-sqlcipher` needs vendored OpenSSL on Windows and the Perl requirement is unacceptable, ADR-0006 may change the build route, not this ADR.
