# ADR-0005: SQLite access layer: rusqlite vs sqlx (comparison, not locked)

Status: **Accepted as the Phase 01 baseline: `rusqlite`** (your Step 3 decision). The comparison below is kept as the rationale record. SQLCipher is a separate decision (ADR-0006) and is **not validated**.
Locked decisions touched: LD-11 (SQLite), spec §5 ("SQLx or equivalent"), INV-13, INV-30 (proposed)
Evidence: [S-05a results](../evidence/step3/s05a-sqlite-access-results.md), spike sources in `spikes/s05-sqlite-access/`

## Decision (approved)
1. **`rusqlite` is the Phase 01 baseline** for the SQLite access layer.
2. The access layer is **isolated behind repository interfaces**. The repository traits live in `pcs-ports` and use only domain types. `rusqlite` and `libsqlite3-sys` appear **only** in `pcs-infra-sqlite`. No `rusqlite::Error`, `Connection`, `Row` or `Statement` types cross into `pcs-domain`, `pcs-ports` or `pcs-application`. Errors are mapped to a domain `RepositoryError` inside the crate.
3. Enforcement: the dependency lint and `cargo-deny` ban `rusqlite` and `libsqlite3-sys` from every crate except `pcs-infra-sqlite` (ADR-0002, INV-30). Migrations are plain portable `.sql` files so the choice stays reversible.
4. A single logical writer and a read pool, as in the requirements below. The async bridge is written once, inside `pcs-infra-sqlite`.
5. **SQLCipher is not validated.** The `sqlcipher` feature is not enabled in the Phase 01 baseline build unless the S-05b results pass the required tests and you approve ADR-0006. Phase 01 builds with plain bundled SQLite and a database-key hook that is a no-op until then. Nothing may call SQLCipher "production-ready" before that approval.
6. Version policy: pin `rusqlite` to an exact version in `Cargo.toml`. `rusqlite` ships frequent 0.x minors, so upgrades are deliberate, tested changes (risk R-27).

## Context
Requirements that depend on this choice: SQLCipher is possible (ADR-0006), Tokio-based core, Windows and Android builds, forward-only migrations with backup (INV-13), keyset pagination at 100K to 500K rows, FTS5, a single logical writer, a backup path usable for manifests and migrations, and long-term maintenance.

## Comparison

| Dimension | rusqlite 0.44.0 | sqlx 0.9.1 (sqlite) |
|---|---|---|
| **SQLCipher integration** | First-class features: `sqlcipher`, `bundled-sqlcipher`, `bundled-sqlcipher-vendored-openssl` [verified]. | No SQLCipher feature. Works through feature unification: enable `libsqlite3-sys` with `bundled-sqlcipher` yourself and use sqlx's `sqlite-unbundled`. Cargo resolved this to one `libsqlite3-sys 0.40.0` [verified in spike]. Less documented path. |
| **Build blocker for SQLCipher on Windows** | OpenSSL needed (`OPENSSL_DIR`) or vendored OpenSSL needing Perl. Both failed here for lack of them [verified]. | Same blocker, same step [verified]. |
| **Async runtime implications** | Synchronous. The core must supply a writer thread and a read pool, and bridge to Tokio with channels or `spawn_blocking` (about 200 lines we own). No runtime coupling. | Async API. Needs a Tokio runtime feature (`runtime-tokio`). Internally it still gives **each connection its own OS thread** behind a bounded channel [verified in source], so it is a convenience wrapper, not true async I/O. A pool of N connections costs N threads. |
| **Single-writer discipline (INV-30)** | We build it explicitly (writer thread). Easy to reason about and test. | Achievable with a write pool of size 1 plus a read pool. Transactions hold a connection across awaits, which needs care to avoid holding a transaction open across provider calls (rule 25). |
| **Windows build** | OK, 28 s cold [measured]. | OK, 39 s cold [measured]. |
| **Android build** | OK for arm64-v8a with cargo-ndk, NDK 28.2 [measured]. Run on a device not tested. | OK for arm64-v8a [measured]. Run on a device not tested. |
| **Dependency footprint** | 15 unique crates, 1.9 MB Windows exe, 2.7 MB Android binary [measured]. | 125 unique crates, 3.3 MB Windows exe, 4.6 MB Android binary [measured]. |
| **Performance (100K rows, Windows)** | Insert 0.72 s. Keyset page p50 0.048 ms. FTS5 p50 1.97 ms [measured]. | Insert 2.45 s (per-row async round trips). Keyset page p50 0.200 ms. FTS5 p50 3.03 ms [measured]. |
| **Performance verdict** | Both are about three orders of magnitude inside the spec targets. Bulk writes should be batched either way. Performance does not separate them. | |
| **Migration strategy** | No built-in runner in rusqlite. Options: our own runner (about 150 lines, full control of backup-before-migrate and checksums), or `refinery` 0.10.0. | `sqlx::migrate!` embeds migrations, checks checksums, supports a locked-applied-history table. No hook for backup-before-migrate (we wrap it). Compile-time macros are optional, and we would not use `query!`, which needs a live database or offline data and complicates cross-compiling. |
| **Backup API** | `backup` feature wraps SQLite's online backup API [verified]. Page-level copy keeps an encrypted database encrypted with the same key. | No backup feature. Use `VACUUM INTO` or drop to the raw handle through `libsqlite3-sys`. How `VACUUM INTO` treats SQLCipher encryption must be verified [UNVERIFIED]. |
| **Version coupling** | `libsqlite3-sys ^0.41.0`, SQLite 3.55.0 in the bundled build. | `libsqlite3-sys >=0.30.1, <0.41.0`, SQLite 3.54.1 in our build. **The two crates cannot be used together.** sqlx lags behind the newest SQLite and `libsqlite3-sys` releases. |
| **Maintenance and stability** | Very active. Six 0.x minor releases between Aug and Dec 2026 [crates.io]. Minor bumps can be breaking, so expect regular small upgrade work. | Slower, steadier cadence: 0.9.0 in May 2026, 0.9.1 in Nov 2026 [crates.io]. Larger project surface, with more features we would not use. |
| **Adoption** | 83M recent downloads. | 71M recent downloads. |
| **FTS5, WAL, foreign keys** | Work [verified]. | Work [verified]. |
| **Testing ergonomics** | Plain synchronous tests. Easy fault injection (failpoints in the writer thread). | Async tests. Fault injection through the pool is more awkward. |
| **Team and project fit** | Matches "single writer thread" in architecture. | Matches a Tokio-first style. |

## Assessment recorded before the decision

- **Technically both work.** Neither is blocked, and both have the same SQLCipher blocker (OpenSSL), which the install plan resolves.
- **rusqlite advantages for this project**: first-class SQLCipher features, the backup API (manifest, migrations, backups), fewer dependencies (a smaller supply chain and attack surface, relevant to a security-sensitive product), lower footprint on mobile, no extra threads per connection, and simpler fault-injection tests.
- **rusqlite costs**: a small async bridge we write and maintain, our own migration runner (or `refinery`), and frequent 0.x upgrades.
- **sqlx advantages**: familiar async API, built-in migration runner, large ecosystem.
- **sqlx costs**: an unofficial SQLCipher path, no backup API, a 125-crate tree, a `libsqlite3-sys` version ceiling, and an async facade over per-connection threads that this architecture does not need.
- **What would change the assessment**: if the SQLCipher decision (ADR-0006) lands on "no SQLCipher", sqlx's gap shrinks to the backup API and dependency size. If the team strongly prefers async repositories and accepts the SQLCipher route risks, sqlx is a defensible choice.

The recommendation was `rusqlite`, and you approved it.

## Options that were considered

| Option | Meaning |
|---|---|
| A. rusqlite | Writer thread, read pool, own migration runner. |
| B. sqlx | Pool-based, `sqlx::migrate!`, SQLCipher through `libsqlite3-sys` unification, backup through `VACUUM INTO` or raw handle. |
| C. Abstract behind a port and choose later | Repositories are already ports (`pcs-ports`). The access layer lives in `pcs-infra-sqlite` only, so the choice does not leak into the domain. We can start with either and replace it, at the cost of rewriting one crate. |

Because the access layer is isolated in `pcs-infra-sqlite`, **the choice is reversible**. The expensive part to change later is the SQL itself and the migration files. Keep both portable by writing plain SQL and avoiding library-specific helpers.

## Requirements that hold under either option

1. One logical writer and a read pool (INV-30). WAL. `foreign_keys = ON` verified at open. `synchronous = FULL`, to be reconsidered with a benchmark.
2. Forward-only numbered `.sql` migrations. A verified backup before any migration. Restore on failure. A golden-database test per schema version (INV-13, rule 10).
3. Keyset pagination only.
4. FTS5 external-content table, maintained in the same transaction as the base table.
5. No provider call inside a transaction (rule 25).
6. Plain, portable SQL files shared by both options.

## Validation still needed (S-05b)
- SQLCipher build with the chosen option on Windows (needs OpenSSL, I-03/I-04) and Android.
- Backup of an encrypted database with the chosen option.
- Re-run the same benchmark with SQLCipher enabled at 10K and 100K rows, plus 500K as a stress case.
- Run the binary on an Android device.

## Consequences
- Positive: first-class SQLCipher features and the online backup API are available. A small dependency tree.
- Negative: we own a small async bridge and a migration runner. Frequent 0.x upgrades.
- Mitigation: isolation behind repository interfaces, pinned versions, plain SQL.
