# M3 Plan: Application Services and Transfer Engine

Status: **Approved, decisions E-1 to E-12 all accepted as recommended.** M3.0 to M3.6 are done (evidence in `docs/evidence/step7/`, final report [m3-report](../evidence/step7/m3-report.md)). M3 awaits your review. Each sub-checkpoint ends with the full gate and its own commit.

Scope: the catalog use cases and the transfer engine of Phase 01, in `pcs-application`, tested end to end with real SQLite and real Local Disk roots (the `pcs-integration-tests` crate) plus the deterministic `FakeProvider` for faults. Designs it implements: [ADR-0011](../adr/0011-transfer-state-machine-and-background-execution.md) (state model, guards G-1 to G-8, recovery table), [provider-contract.md](../02-architecture/provider-contract.md) (CC-1 orchestration limits, error classes), [local-disk-provider.md](../02-architecture/local-disk-provider.md) sections 5 and 7, [data-model.md](../02-architecture/data-model.md), [invariants.md](../00-governance/invariants.md).

Out of scope (unchanged gates):
- Telegram, TDLib, any `pcs-infra-telegram` code. The compliance gate stays closed.
- Encryption, key management, recovery manifests (M4). M3 transfers are `encryption_mode = NONE`.
- Flutter, the Rust bridge, an async runtime (M5, composition root).
- Android and iOS execution adapters. M3 defines the `PlatformExecution` port and a fake only. CI (C-6) is M6.
- Cache, previews, search, collections and tags use cases. They are not needed for Phase 01 acceptance criterion 5. *(Assumption. Tell me if you want any of them in M3.)*

## 1. What already exists (M1 and M2) and what M3 adds

| Exists | Where |
|---|---|
| Four-dimension job state machine with guards G-1 to G-8, `apply` and `validate`, model-based test | `pcs-domain::transfer` |
| `transfer_jobs`, `transfer_events`, unique active key index, DB checks for G-1 and G-4, lease columns | migrations 0001 and 0002 |
| Repository ports for jobs, events, conflicts, objects, source states | `pcs-ports::repos` |
| Provider contract v1, cancellation, failpoints, `FakeProvider`, `block_on`, contract suite | `pcs-ports`, `pcs-testkit` |
| Local Disk provider (managed root, user directory), trash, restore, purge, recovery | `pcs-infra-localdisk` |
| Import use case | `pcs-application::import` |

**No new migration is expected.** The schema already holds leases, retry fields, reconciliation state and events. Download temp files sit next to their target (`<target>.pcs-part`), so recovery finds them from the job's `target_path` and needs no registry. If a check during M3.0 shows a missing column, I will stop and propose migration 0005 before writing it.

M3 adds, in `pcs-application` (ports only, no infrastructure, no UI):

| Module | Content |
|---|---|
| `catalog` | create, rename and move folders and entries, reference copy |
| `delete` | delete planner, logical delete and restore of entries, physical trash, restore and purge of storage objects with the last-valid-copy check |
| `transfer::jobs` | create jobs, idempotency, queries |
| `transfer::engine` | scheduler, leases, preflight, upload, download, verify, replicate, retry, cancel, pause, suspend |
| `transfer::reconcile` | reconcile-before-retry, adoption, duplicates |
| `transfer::recovery` | startup recovery (ADR-0011 table) |
| `locks` | in-process keyed locks so operations on one storage object or trash item never interleave |

Each module exposes use-case functions that take an explicit dependency struct (as `import` does). There is no application-wide facade and no service container.

## 2. Design

### 2.1 Layers and runtime
- Domain rules and short repository operations stay synchronous. Provider calls are async (`BoxFuture`).
- **The engine is runtime-free** (C-1, R7). It exposes `run_job(job_id, ctx) -> Future` and a pure `Scheduler::next(now, limits) -> Vec<JobId>` decision function. It never sleeps: a retry sets `next_attempt_at`, and the driver wakes the scheduler. The test driver is a small bounded std-thread loop in `pcs-testkit`. The production driver and timers belong to the composition root (M5). See decision E-1.

### 2.2 Write-ahead and transaction rules (INV-12, INV-23, INV-32)
For one upload attempt:
1. **Preflight** (no transaction held across it): capabilities, size against `max_object_size` (INV-27), source readable, free space where known.
2. **Intent, one short transaction:** create the `PENDING` storage object with its marker, commit `remote_outcome = IN_FLIGHT` (event `ProviderBegan`), commit the lease.
3. **Provider call** (`put`), outside any transaction. Progress goes to an in-memory sink.
4. **Result, one short transaction:** `Stored` gives `mark_stored`, phase `VERIFYING`. `Unknown` gives `reconciliation = REQUIRED`. An error maps to a job event.
5. **Verify:** read back with `verify(Hash)` (Local Disk) or compare the provider's trusted hash. `VERIFIED_HASH` only through `record_verification` (INV-22). Then `COMPLETED`.

A source whose hash differs from the recorded plaintext hash (changed during the upload) is not silently accepted: the object is recorded with `verification = FAILED`, a `REMOTE_HASH_MISMATCH` conflict opens, the job fails permanently, and nothing is deleted.

### 2.3 Error mapping (provider-contract.md section 8)
`Retryable`, `Io` retry with backoff. `RateLimited` waits at least the stated time and lowers concurrency. `InsufficientSpace` is retryable after user action. `Permanent`, `TooLarge`, `Collision`, `Unsupported`, `InvalidLocator` fail permanently. `NotFound` on verify marks the object `MISSING` and opens a conflict. `AuthRequired` suspends (`AUTH_REQUIRED`), never fails. `Cancelled` ends the attempt, except after a provider's commit point: a `Stored` result wins over a pending cancel (CN-4). `Unavailable` suspends (`PROVIDER_DISABLED`). `PutOutcome::Unknown` goes to reconciliation.

### 2.4 Reconciliation, leases and recovery
- **Reconcile before retry (G-1):** `find_by_marker`. Found: adopt (`mark_stored`) and verify. Absent: after the provider's settle delay (0 for Local Disk), retry with the same marker. More than one: `REMOTE_DUPLICATE` conflict, job fails, nothing deleted.
- **Leases (decision E-5):** a lease names the engine instance that holds it. At startup, every lease from another instance is stale, whatever the wall clock says. This avoids depending on a clock that can jump (fault-matrix row 17).
- **Startup recovery** follows the ADR-0011 table exactly, before the scheduler starts. Local Disk's own recovery scan already ran when the provider opened.
- **Physical delete is write-ahead too:** the object is marked `DELETING` before `provider.trash`, then `mark_trashed` with the `TrashRef`. A crash between the two is repaired from `list_trash` and the locator at startup, or reverted to `PRESENT`.

### 2.5 Concurrency (CC-1, K-5, C-8)
Global and per-provider limits. Priority order, then oldest first. Per-item keyed locks serialize operations on the same storage object or trash item (the provider does not, see M2.6a limitations). SQLite stays single-writer. M3.6 measures read waits under engine load and decides C-8 (reader pool) and K-5 (`with_write` wrapper) with numbers.

### 2.6 Delete semantics (C-5, INV-10, INV-11, INV-19)
- **Logical** (trash an entry or an asset's entries): catalog only. It never calls a provider (this is T-1).
- **Physical** (`RemoveStorageObject`, `RemoveAllReplicas`): a `DeletePlan` is produced and shown first. Execution needs the matching `Confirmation`. Provider `trash` and `restore` are used, never an immediate delete.
- **Purge:** only after the last-valid-copy check. The application alone constructs `PurgeConfirmation`. A damaged or orphaned trash item still needs `ConfirmedIncludingLastCopy` (enforced by the provider).

### 2.7 Files outside providers
The application cannot hash or publish files itself (it has no `sha2` and no file-system access by design). A small port `LocalFiles` in `pcs-ports` provides `hash_file`, `publish_no_replace`, `remove` and `file_len`. Local Disk implements it with the same no-replace hard-link publication as M2.6a. Downloads write `<target>.pcs-part` in the target's directory, verify the hash, then publish without replacing (INV-09). Decision E-4.

## 3. Sub-checkpoints

Each ends with the full gate, an evidence file in `docs/evidence/step7/`, and its own commit. The workspace builds at every step. Android is a local cross-compile only, as before.

| # | Content | Done when |
|---|---|---|
| M3.0 | Foundations: `LocalFiles` port and Local Disk implementation, id generator and system clock (E-2, E-3), `PlatformExecution` port, `Diagnostics` port, testkit extensions (advancing clock, driver, scripted provider faults), `put` no-replace publication (E-10) | New ports have tests. The hardened `put` has race tests like M2.6a. Gate green |
| M3.1 | Catalog use cases: folders, entries, rename, move, reference copy | CU-1 to CU-9 pass |
| M3.2 | Delete planner, logical delete and restore, physical trash, restore and purge with the last-valid-copy check | DX-1 to DX-10 pass. **T-1 closed** |
| M3.3 | Transfer engine core: jobs, scheduler, leases, preflight, upload, download, verify, retry, cancel, pause, suspend, limits, progress | EN-1 to EN-15 pass (done, [evidence](../evidence/step7/m3.3-engine-core.md)) |
| M3.4 | Reliability: write-ahead intent, unknown outcomes, reconciliation, startup recovery, kill matrix | RR-1 to RR-8 pass (done, [evidence](../evidence/step7/m3.4-reliability.md)) |
| M3.5 | Replication to a second provider, multi-copy last-copy rules (E-8) | RE-1 to RE-4 pass (done, [evidence](../evidence/step7/m3.5-replication.md)) |
| M3.6 | Headless run, 4 GiB through the engine, SQLite contention measurement, M3 report | Section 5 criteria met |

## 4. Test cases

### 4.1 Catalog (M3.1)
| ID | Test |
|---|---|
| CU-1 | Create a folder or entry: the name is stored as NFC. A name that collides (identical, NFC or case) gives `Collision` and changes nothing |
| CU-2 | Rename: collision with a live sibling is refused with no change. A case-only rename of the same entry is allowed |
| CU-3 | Move an entry or folder is a single-row update. Property test over random trees: storage objects before and after are equal (INV-05, INV-31) |
| CU-4 | Moving a folder under its own descendant is rejected |
| CU-5 | Reference copy creates a `REFERENCE` entry on the same asset, no new storage object, and handles a name collision as a conflict |
| CU-6 | Every use case is one transaction. A failure injected at each repository call leaves no partial rows |
| CU-7 | Catalog-only use cases make zero provider calls (recording `FakeProvider`) |
| CU-8 | Two creates of the same name racing on real SQLite: exactly one wins, the other gets `Collision` (unique index) |
| CU-9 | Revisions increase on every change. A stale expected revision is rejected |

### 4.2 Delete (M3.2)
| ID | Test |
|---|---|
| DX-1 | **T-1:** trashing an entry makes no provider call. The asset's storage objects are untouched. Other entries on the asset stay |
| DX-2 | `plan_delete` for each scope counts valid copies and sets `removes_last_valid_copy` correctly. No scope has a default (compile-time) |
| DX-3 | Executing a plan with an insufficient `Confirmation` is rejected, with nothing changed |
| DX-4 | `RemoveStorageObject`: `DELETING`, then `provider.trash`, then `TRASHED` with the `TrashRef`. Restore returns it to `PRESENT` at the same or an alternative locator |
| DX-5 | Crash (failpoint) between `provider.trash` and the catalog update: startup repairs it either way. No object ends up unreachable and unrecorded |
| DX-6 | Purge needs the last-copy check first. The last valid copy needs `ConfirmedIncludingLastCopy` |
| DX-7 | `RemoveAllReplicas` with two providers trashes both copies. Entries and asset remain |
| DX-8 | Restore of an entry whose name is taken opens a conflict and never overwrites or merges |
| DX-9 | Trashed entries are hidden from listings. Their asset and objects remain |
| DX-10 | A catalog restore after a failed provider restore (the M2.6a collision) leaves the object `TRASHED` with a valid `TrashRef` |

### 4.3 Engine (M3.3)
| ID | Test |
|---|---|
| EN-1 | A second job with the same active idempotency key returns the existing job (unique index) |
| EN-2 | Upload from an external file to a managed root: states, hashes equal, `VERIFIED_HASH` only after read-back, job `COMPLETED`, append-only events |
| EN-3 | A file over the provider's limit is refused in preflight before any bytes move (INV-27, G-8) |
| EN-4 | Download: temp beside the target, hash verified, no-replace publish. An existing target gives a `Collision` conflict and is not touched. A `.part` file is never visible as complete (INV-09) |
| EN-5 | Verify job: a flipped byte gives `FAILED` verification and a conflict. A missing object gives `MISSING` and a conflict. Nothing is deleted |
| EN-6 | Retry and backoff with an injected clock: attempts, `next_attempt_at`, jitter bounds, exhaustion gives `EXHAUSTED` and `FAILED` (G-6). Clock jumps in both directions stay sane (fault row 17) |
| EN-7 | `RateLimited(wait)`: the next attempt is at least `wait` away, concurrency drops, no retry storm (fault row 12) |
| EN-8 | Cancel before start, mid-transfer, and after the commit point (the result is `Stored`, CN-4). Temp files cleaned |
| EN-9 | Pause and resume. Suspend reasons set and clear. A user event never clears a system suspension and the reverse (G-7). `AuthRequired` suspends the job, does not fail it, and leaves the catalog untouched (fault row 4) |
| EN-10 | Per-provider and global concurrency limits are never exceeded. Higher priority runs first |
| EN-11 | Disk full on the destination: retryable after user action, temp cleaned, catalog consistent (fault row 10) |
| EN-12 | Progress is monotonic. Database writes for progress stay below a fixed rate regardless of chunk count |
| EN-13 | No provider call happens inside a transaction at any engine step (INV-12) |
| EN-14 | Two operations on one storage object never interleave. Operations on different objects run in parallel |
| EN-15 | The whole flow runs with no UI, no Flutter and no async runtime (INV-28) |

### 4.4 Reliability (M3.4)
| ID | Test |
|---|---|
| RR-1 | **Kill matrix** (fault row 2): crash after the intent commit, after `ProviderBegan`, after the provider accepted, after the provider response and before the result commit, and after the result commit. After restart and recovery: no duplicate object, no orphan without a conflict, the original untouched, the job in the state ADR-0011 prescribes |
| RR-2 | `PutOutcome::Unknown`, stored and not stored (fault row 1 family): reconciliation runs first, and `put` is not called again until it is done. Stored is adopted. Not stored retries with the same marker |
| RR-3 | Two objects with one marker give `REMOTE_DUPLICATE`, the job fails, nothing is deleted (fault row 14) |
| RR-4 | Every row of the ADR-0011 startup recovery table is exercised |
| RR-5 | A lease from another instance is recovered. A live instance's lease is never stolen |
| RR-6 | Download killed mid-write: the `.part` file is removed or never visible as complete (fault row 3) |
| RR-7 | Model-based test: random events and failpoints keep the catalog invariants. No `VERIFIED` without a verification, no storage object without an intent record, no active job pair with one key |
| RR-8 | Guards G-1 and G-4 hold at the SQLite layer: the database itself rejects the illegal rows |

### 4.5 Replication and multi-copy (M3.5)
| ID | Test |
|---|---|
| RE-1 | Replicate from one managed root to another: two storage objects on one asset, both `VERIFIED_HASH` |
| RE-2 | Removing one of two replicas needs no last-copy confirmation. Removing the last needs `ConfirmedIncludingLastCopy` (INV-11) |
| RE-3 | A source copy that failed verification is not replicated |
| RE-4 | Replication uses a bounded temporary file and removes it on success, failure and cancel |

### 4.6 Headless, scale and contention (M3.6)
| ID | Test |
|---|---|
| HD-1 | Upload, verify, download and replicate of a 4 GiB file through the engine with the peak working set below 64 MiB, measured from outside the process as in M2.6 |
| HD-2 | N concurrent jobs and catalog reads: measure read waits and writer queue time on SQLite. Record the numbers and decide C-8 and K-5 |
| HD-3 | Import of a large synthetic tree (10K and 100K files) timed, as a first measurement (a risk carried from M2). **A measurement, not an acceptance threshold** |

## 5. Acceptance criteria

| # | Criterion |
|---|---|
| M3-A1 | Gate green on Windows: fmt, clippy `-D warnings`, all tests, arch-lint, `cargo deny` (licenses, bans, sources, advisories), release build |
| M3-A2 | All tests in section 4 pass, or are marked deferred or platform-limited with a reason. No test of a behavior the code does not have |
| M3-A3 | Phase 01 acceptance criterion 5 (upload, download, rename, move, copy or reference, delete semantics) is met at the catalog and Local Disk level, with the one declared exception that the UI does not exist yet |
| M3-A4 | Fault-matrix rows 1, 2, 3, 10, 12, 14 and 17 pass. Rows 4 and 6 pass at engine level with scripted faults. Rows 5 and 7 to 9, 11, 13, 15 and 16 are not M3 |
| M3-A5 | Invariants INV-04, 05, 07, 08, 09, 10, 11, 12, 19, 22, 23, 27, 28, 31 and 32 are each covered by a named test |
| M3-A6 | No async runtime anywhere in the graph (R7). `pcs-application` has no infrastructure dependency, not even in tests (R3, R8). New external dependencies: none, unless you approve a list first |
| M3-A7 | HD-1 passes: bounded memory for a 4 GiB transfer through the engine |
| M3-A8 | HD-2 numbers recorded, and C-8 and K-5 decided with them |
| M3-A9 | Evidence and a final report in the M2 format, with limitations and unverified items stated. Android remains cross-compile only. No claim about Linux, macOS, iOS or a second volume |

## 6. Decisions I need from you

Recommendations are mine. Nothing here is applied before you answer.

| ID | Question | Recommendation | Why |
|---|---|---|---|
| E-1 | Engine and runtime: a runtime-free engine with a std-thread test driver (M5 supplies the production driver), or adopt an async runtime now? | **Runtime-free engine.** No runtime until M5 | Keeps C-1 and R7. The engine is mostly state transitions around awaited provider calls |
| E-2 | Dependencies: M3 adds none. Logging goes through a std-only `Diagnostics` port with typed, redacted events (no absolute paths, secrets as `[REDACTED]`). UUIDv7 ids are laid out by hand into the existing 16-byte `IdGenerator`. No `tracing`, no `getrandom`, no `uuid/v7` | **Agree.** Revisit `tracing` and `getrandom` at M4 or M5 | Zero new supply-chain surface. Real key-grade randomness is M4's job, not M3's |
| E-3 | Where do the production clock and id generator live? | **In `pcs-core-api`** (the composition root), with unit tests there. M3 tests use the deterministic ones in `pcs-testkit` | Avoids a new crate. The alternative is a small `pcs-infra-system` crate |
| E-4 | A new port `LocalFiles` (hash, publish without replace, remove) implemented by Local Disk | **Agree** | The application needs these and must not own file-system code or `sha2` |
| E-5 | Lease model: leases are per engine instance and every foreign lease is stale at startup, versus wall-clock expiry with heartbeats | **Per instance** | A jumping clock cannot cause a stolen or an immortal lease |
| E-6 | Pause and resume for Local Disk (resume across restarts was deferred, O-4): pausing stops the running attempt, and resume restarts the transfer from byte 0, documented | **Agree** | Honest and simple. Providers with real resume can declare it later |
| E-7 | Download to an existing file: fail with a `Collision` conflict and never rename automatically | **Agree** | Matches the never-overwrite, never-merge rule. The UI can offer a new name later |
| E-8 | Include replication to a second provider (M3.5)? | **Yes** | It is the only realistic way to test the last-valid-copy rules with several real copies. The plan stays valid without it, but INV-11 would then be tested on fixtures only |
| E-9 | Retry constants: 8 attempts, base 5 s, factor 2, cap 15 min, 20% jitter (proposed in ADR-0011). Settle delay 0 for Local Disk | **Agree** | Already proposed and reviewed. Configurable per provider |
| E-10 | `put` still commits with `rename` inside the PCS-owned managed root (the one M2.6a left out). Harden it with the same no-replace publication | **Yes, as the first item of M3.0 with its own commit and race tests**, because M3 makes puts concurrent | Same class as the restore race. Small change |
| E-11 | Per-item serialization lives in the application (keyed in-process locks), not in the provider | **Agree** | One place for policy. Cross-process races stay the provider's job (M2.6a) |
| E-12 | Collections, tags, search and cache use cases stay out of M3 | **Agree** | Not needed for Phase 01 criterion 5 |

## 7. Risks and limits stated up front

1. A single process and a single machine. No Linux, macOS, Android or iOS runtime results, no second volume. M3 does not change that.
2. **Fast change detection is not integrity.** The engine must keep catalog freshness and content verification separate everywhere it reports status.
3. Local Disk cannot test provider-side uncertainty (`Unknown`, eventual consistency, rate limits). Those paths are tested with `FakeProvider` and scripted faults. **They are not validated against Telegram**, and nothing in M3 claims they are.
4. Provider uncertainty about *absence* is the weak point of reconcile-before-retry. The settle delay and a second lookup exist for Telegram and are only designed, not measured, in M3.
5. The test driver is not the production scheduler. Timer, wake-up and platform-lifetime behavior are verified in M5 and on devices.
6. Large-tree import performance and SQLite contention are measured in M3.6, and the thresholds, if any, are your decision after seeing the numbers.
7. The engine's pause semantics for Local Disk restart a transfer from zero (E-6).
