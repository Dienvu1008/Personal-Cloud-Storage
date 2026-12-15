# Testing Strategy

Status: proposed. It extends spec §22. Every locked invariant has at least one automated test (see [invariants.md](../00-governance/invariants.md)).

## 1. Principles

- Test the state machines exhaustively (transition tables), test the data flows with faults, test the performance with generated data, and test Telegram only against test data centers.
- Critical operations get negative and fault-injection tests, not only success paths (rule 15).
- Time, randomness, filesystem, network and keystore are injected (rule 21), so tests are deterministic.
- Evidence (reports, benchmark JSON) is stored per phase under `docs/evidence/phase-NN/`.

## 2. Test layers

| Layer | Scope | Tools | When |
|---|---|---|---|
| Unit | Domain invariants, folder tree, state machines, capability checks, hash and envelope code, cache policy | `cargo nextest`, `proptest` | Every commit |
| Property / model-based | Folder tree operations vs a reference model. Transfer state machine under random event sequences. Delete planner never removes the last valid copy. | `proptest` | Every commit |
| Contract | One suite that every provider must pass: Local Disk, a fake provider, and later Telegram against test DCs | Shared test crate in `pcs-testkit` | Every commit (fake, Local Disk). Scheduled (Telegram). |
| Integration | SQLite repositories, migrations, Local Disk provider, transfer queue, reconciliation, encryption plus recovery | Real SQLite and real files in temp dirs | Every commit |
| Fault injection | See §3 | `fail` failpoints, a `FaultyProvider`, a fault-injecting filesystem, process kill harness | Every commit (fast set), nightly (full) |
| End-to-end | First launch to restart recovery, on Windows and Android | Flutter `integration_test` and a scripted core | Per phase, nightly |
| UI | Widget tests, golden tests for layouts, virtualization checks | `flutter test` | Every commit |
| Fuzz | Manifest parser, envelope parser, locator parsers, path normalization | `cargo-fuzz` (nightly toolchain is installed) | Scheduled |
| Performance | See §5 | `criterion`, custom generators | Per phase and on a schedule |
| Security | Log canary tests, secret scanning, tamper tests, dependency policy | Unit tests, Gitleaks, `cargo-deny` | Every commit |
| Architecture | Dependency lint (INV-01), forbidden-text scan, `unsafe` allowlist | `cargo metadata` test, `cargo-deny`, grep | Every commit |

## 3. Fault injection matrix

Mapped to the spec's failure scenarios (§19) and to the invariants they protect.

| # | Scenario | Injection | Expected result | Invariants |
|---|---|---|---|---|
| 1 | Internet disconnected during upload | `FaultyProvider` returns network error mid-stream. Telegram: drop connection. | Job becomes `SUSPENDED` or `FAILED_RETRYABLE`. Local original intact. No `VERIFIED`. Resumes after reconnect. | 07, 08 |
| 2 | App terminated during upload | Failpoints after intent write, after provider accept, after provider response and before DB commit, then kill the process | Restart reconciles via marker. No duplicate. No orphan without a conflict record. | 08, 11, 23 |
| 3 | Device restarted during download | Kill during write | `.part` file cleaned or resumed. No partial file visible as complete. | 09 |
| 4 | Telegram authorization expires | Provider returns `AuthRequired` | Provider `AUTH_REQUIRED`. Jobs paused, not failed. Catalog untouched. | 12 |
| 5 | Telegram account unavailable (ban, unreachable) | Persistent permanent error | Provider `ERROR`. Local data and cache usable. Clear message. | 12 |
| 6 | Telegram channel deleted | Remote lookup returns not found | Objects `MISSING`. Conflicts opened. Assets stay in the catalog. Prompt for re-upload from a local copy. | 11, 12 |
| 7 | Remote message deleted | Deletion update or reconcile gap | `REMOTE_MISSING` conflict. No automatic catalog deletion. | 11 |
| 8 | Local database corrupted | Overwrite bytes in a copy of the DB | Integrity check fails with a clear error. Offer restore from backup or manifest. Original untouched until the user confirms. | 13, 15 |
| 9 | Cache directory unavailable | Remove or lock the directory | Cache disabled gracefully. Authoritative data untouched. | 06 |
| 10 | Disk full | Fault filesystem returns `ENOSPC` | Job fails with a retryable class. Temp files cleaned. No corrupted catalog. | 09, 12 |
| 11 | Encryption key unavailable | Keystore returns not found | Reads blocked with `KEY_UNAVAILABLE` conflict. No data change. Recovery flow offered. | 20 |
| 12 | Rate limit | Provider returns `RateLimited(wait)` | Engine waits at least `wait`. Concurrency reduced. No retry storm. | 08 |
| 13 | Expired file reference | Telegram: invalid file id | Re-resolve from the message, retry once. | 08 |
| 14 | Duplicate remote objects | Two objects with one marker | `REMOTE_DUPLICATE` conflict. Nothing deleted. | 11 |
| 15 | Crash during migration | Kill at each migration step | Backup restored or migration completes. Row counts and hashes match. | 13 |
| 16 | Crash during manifest import | Kill mid-import | Target database unchanged (import goes to a new file and is swapped atomically). | 15 |
| 17 | Clock jumps | Injected clock | Backoff and leases stay sane. | 08 |

Process-kill harness: tests spawn the core as a child process with an environment variable naming a failpoint. The failpoint aborts the process. The test reopens the data directory and runs the recovery assertions. This runs on Windows first, then Android through instrumentation.

## 4. State machine tests

For each machine (transfer job, storage object, verification, asset, conflict, provider connection):

1. A table lists every (state, event) pair with its expected next state or error.
2. A test asserts the implementation matches the table for all pairs.
3. A model-based test applies random event sequences and asserts safety properties (for example: no path reaches `VERIFIED_HASH` without a verified event, no `COMPLETED` job lacks a verification record).

Mobile suspension tests drive `AppSuspending`, `AppResumed`, `NetworkLost`, `NetworkRestored`, `ProcessKilled`, `Restart` events from a simulator (ADR-0011). A device test on Android validates the foreground service and the Android 15 `dataSync` timeout (`adb shell am compat enable FGS_INTRODUCE_TIME_LIMITS <package>` and `device_config put activity_manager data_sync_fgs_timeout_duration <ms>`, from Android documentation).

## 5. Performance and scale

Datasets: 1K, 10K, 100K files, and 500K as a stress case (spec §18). Generated synthetic catalogs with realistic name, size, MIME, tag and folder distributions. Telegram throughput is measured only on real or test DC traffic and is reported separately. **Synthetic data is never presented as evidence of Telegram performance.**

| Measurement | Target | Method |
|---|---|---|
| Open an indexed folder | < 200 ms | Keyset-paginated query with timing on the Rust side and on the Dart side |
| Local metadata search | < 500 ms | FTS5 plus filters at 100K |
| First visible page | < 200 ms | End-to-end in a release build |
| Cached thumbnail load | < 100 ms | Cache hit path |
| Database size | recorded | per 1K, 10K, 100K, 500K rows, with and without SQLCipher |
| Memory | recorded | Peak RSS during indexing and listing. A cap for large-file transfer, regardless of file size. |
| Cold start | recorded | Release build, mid-range Android and Windows |
| Incremental indexing | recorded | |
| Cache hit rate | recorded | |
| Transfer throughput | recorded | Local Disk and Telegram test DC |

Benchmarks run on release builds, report hardware and versions, and compare against the previous run. A regression above a set threshold fails the nightly job.

## 6. Migration tests (INV-13)

- A committed golden database exists for each schema version, populated with representative rows including tombstones.
- A test migrates each golden database to the latest version and checks row counts, key hashes, foreign keys and `integrity_check`.
- A test simulates a crash at each migration step.
- A pre-migration backup is verified before the migration runs.

## 7. Recovery tests (INV-15)

**Clean-installation key recovery (approved requirement):** tests R-1 to R-11 in ADR-0010 run on a fresh data directory with **no original local database**, no manifest and no key bundle (R-1), then with a manifest (R-2). They cover BIP-39 official vectors for 256-bit entropy, our own known-answer vectors for the derivation scheme on Windows and Android, wrong or reordered words, a phrase from another installation, tampered headers, and the refusal of encrypted uploads before confirmation.


1. Build a catalog with folders, assets with several entries (logical references), tags, collections, encrypted and unencrypted objects. Run it with the `telegram` feature **off** (INV-29): recovery must work with Telegram unavailable.
2. Export a manifest.
3. Delete the database and the cache. Keep a Local Disk provider tree and a fake remote.
4. Restore into a fresh install directory.
5. Assert asset ids, folder tree, tags, hashes and locator mappings equal the original, and that every object starts `UNVERIFIED` and then reconciles.
6. Repeat with: wrong key, truncated manifest, tampered manifest, newer unsupported schema version, no manifest (salvage path).

## 8. Telegram integration tests

The prepared plan for the test-server spike is [telegram-test-server-spike-plan.md](telegram-test-server-spike-plan.md). It has not been run and needs your credentials and explicit authorization.

- Run only on **Telegram test data centers** with reserved test numbers until gate G-2 is passed (platform matrix §5).
- Excluded from default CI. Run by hand or by a scheduled job with credentials from a secret store.
- Use a mock TDLib JSON server for CI to test the adapter's request/response handling and error mapping (rate limit, expired reference, auth required) with recorded fixtures.
- Never use a real personal account for automated tests.

## 8a. Validation levels (ADR-0015)
Reports never merge CI results and real-device results. Levels: V0 not validated, V1 CI build, V2 CI test (host, emulator, simulator), V3 real device or real OS session, V4 release channel. A platform at V1 or V2 is not reported as "supported". OS-lifecycle behavior (background execution, keystore, permissions, power) needs V3. **iOS TDLib background behavior is tested separately on a physical iPhone** (ADR-0011 tests iOS-1 to iOS-7). It is not inferred from simulators, from CI, or from URLSession background-session behavior, which is not assumed to apply to MTProto transfers.

## 8b. New test areas from approved decisions
| Area | Tests |
|---|---|
| `FileEntry` (AQ-04) | Property tests: rename, move, logical reference, trash, restore, purge never change the set of storage objects. Sibling-name uniqueness across entries and folders. Delete scope tests for the four scopes. |
| Transfer dimensions (AQ-06) | Per-dimension transition tables. Guards G-1 to G-8. Model-based random events with the validity predicate checked after every step. Upload with `IN_FLIGHT` cannot be retried before reconciliation. |
| Recovery readiness (AQ-09) | `recovery_state` transitions including crash between `KEY_GENERATED` and `CONFIRMED`. No encrypted upload unless `CONFIRMED`. Policy for one provider does not affect another. Retype confirmation rejects wrong groups. |
| Previews and temp files (AQ-10) | Canary-string scan of the data directory after open, preview, crash and startup cleanup. Encrypted cache entries unreadable without the key. Log canary test. |
| Manifest independence (AQ-08) | Full export, verify and restore suite with the `telegram` feature off. |

## 9. CI plan (ADR-0015)

| Job | Platform | Trigger |
|---|---|---|
| fmt, clippy (deny warnings), `cargo-deny`, Gitleaks, architecture lint | Linux runner | Every push |
| Unit, property, contract, integration | Windows (primary), Linux | Every push |
| Flutter analyze and widget tests | Windows, Linux | Every push |
| Android build and instrumentation tests | Linux runner with emulator, plus manual device runs | Nightly |
| TDLib native builds (Android ABIs, Linux, macOS, iOS) | Linux and macOS runners | On version change |
| Fuzz (time-boxed) | Linux | Nightly |
| Performance benchmarks | Fixed Windows runner or this machine | Weekly and per phase |
| macOS and iOS build and tests | macOS runner | Per phase (portability) |

## 10. Exit evidence per phase

Each phase report lists tests executed, pass counts, coverage (via `cargo-llvm-cov` for the Rust crates), fault-injection results, benchmark outputs and the invariant coverage matrix. A phase with an unverified acceptance criterion is not complete.
