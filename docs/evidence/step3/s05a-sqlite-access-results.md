# Evidence: S-05a rusqlite vs sqlx (plain bundled SQLite)

Machine: this Windows 11 development machine. Release builds, `opt-level = 3`. Single run per row count (no repetition), so treat differences under about 2x as noise. Source: `spikes/s05-sqlite-access/`.

Schema: `file_assets` (16-byte BLOB id, folder id, name, normalized name, ext, size, status), index `(folder_id, status, name_norm, id)`, external-content FTS5 table. 100 folders. WAL, `synchronous=FULL`, `foreign_keys=ON`.

## Results (Windows x86_64, MSVC)

| Metric | rusqlite 0.44.0 (SQLite 3.55.0), 10K rows | sqlx 0.9.1 (SQLite 3.54.1), 10K rows | rusqlite, 100K rows | sqlx, 100K rows |
|---|---|---|---|---|
| Insert (one transaction, per-row statements) | 0.05 s | 0.18 s | 0.72 s | 2.45 s |
| FTS5 build from content table | 0.02 s | 0.02 s | 0.14 s | 0.16 s |
| Database size | 2.2 MiB | 2.2 MiB | 21.5 MiB | 21.5 MiB |
| Reopen + first query | 4.7 ms | 6.7 ms | 2.0 ms | 3.5 ms |
| Keyset page (100 rows) p50 / p95 | 0.034 / 0.093 ms | 0.129 / 0.517 ms | 0.048 / 0.079 ms | 0.200 / 0.337 ms |
| FTS5 prefix query p50 / p95 | 0.192 / 0.543 ms | 0.295 / 0.695 ms | 1.965 / 3.073 ms | 3.033 / 4.273 ms |

Both are far inside the spec targets (folder open < 200 ms, search < 500 ms) at 100K rows. FTS5 worked in both bundled builds. The sqlx insert slowdown comes from one async round trip per statement to the connection's worker thread. Batching removes most of it. It does not affect read latency in any way that matters here.

## Build and footprint

| | rusqlite | sqlx |
|---|---|---|
| Windows release build (cold, with downloads) | 28 s | 39 s |
| Unique crates in dependency tree | 15 | 125 |
| Windows release exe size | 1.9 MB | 3.3 MB |
| Android arm64-v8a build (cargo-ndk, NDK 28.2, API 24) | OK, 39 s, 2.7 MB binary | OK, 48 s, 4.6 MB binary |

Not tested: running on Android, x86_64 Android, other platforms.

## SQLCipher build attempts (no installation performed)

| Attempt | Result |
|---|---|
| `rusqlite` feature `bundled-sqlcipher` on Windows MSVC | Fails in `libsqlite3-sys` build script: OpenSSL location variables (`OPENSSL_DIR`, ...) not set |
| `rusqlite` feature `bundled-sqlcipher-vendored-openssl` | Fails in `openssl-sys`: `perl` not found. (Git for Windows ships an MSYS Perl. I did not try it because it is MSYS-based and putting Git's `usr\bin` on PATH shadows MSVC's `link.exe`.) |
| `sqlx` 0.9.1 with feature `sqlite-unbundled` plus a direct `libsqlite3-sys 0.40` dependency with `bundled-sqlcipher` | Cargo resolves a **single** `libsqlite3-sys v0.40.0` used by both `sqlx-sqlite` and the project. It fails at the same point: `OPENSSL_DIR` not set |

Conclusions:
- SQLCipher is reachable from both libraries, and the blocker is identical: an OpenSSL development install for the Windows target. The planned vcpkg route (I-03, I-04) or a native Perl would resolve it. vcpkg also fetches its own Perl and NASM for the OpenSSL port [standard vcpkg behavior, to be confirmed at install].
- `sqlx-sqlite 0.9.1` requires `libsqlite3-sys >=0.30.1, <0.41.0`. `rusqlite 0.44.0` requires `^0.41.0`. The two cannot coexist in one dependency graph (the native `links = "sqlite3"` rule). A project uses one of them.
- sqlx does not enable its own SQLCipher support. The route is feature unification on `libsqlite3-sys`.

## Release cadence observed (crates.io)

| Crate | Recent releases |
|---|---|
| rusqlite | 0.40.2 (Aug 2026), 0.41.0 (Oct 24), 0.41.1 (Oct 28), 0.42.0 (Nov 11), 0.43.0 (Nov 15), 0.44.0 (Dec 10) |
| sqlx | 0.8.6 (May 2025), 0.9.0 (May 2026), 0.9.1 (Nov 2026) |
| Recent downloads (crates.io) | rusqlite 83M, sqlx 71M |

rusqlite ships a new 0.x minor roughly every two to four weeks lately. Each 0.x minor can be a breaking change.

## Source facts

- `sqlx-sqlite` gives every connection a dedicated OS thread and talks to it over a bounded channel (`ConnectionWorker`, `thread::Builder::spawn`, `flume::bounded`). Its async API is a wrapper over a blocking SQLite thread, as expected. [verified from `sqlx-sqlite/src/connection/worker.rs`]
- `sqlx-sqlite` features: `bundled`, `unbundled`, `migrate`, `offline`, `load-extension`, `deserialize`, `preupdate-hook`, `unlock-notify` and type integrations. No SQLCipher feature. No backup-API feature. [verified]
- `rusqlite` features include `bundled`, `sqlcipher`, `bundled-sqlcipher`, `bundled-sqlcipher-vendored-openssl`, `backup`. [verified]
