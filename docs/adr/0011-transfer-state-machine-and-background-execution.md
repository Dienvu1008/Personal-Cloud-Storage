# ADR-0011: Transfer state model, mobile background execution and duplicate-upload prevention

Status: Proposed. AQ-06 approved with the condition to avoid a single oversized enum and to separate lifecycle status, execution state, retry classification and recovery/reconciliation state. This revision does that.
Locked decisions touched: INV-07, INV-08, INV-09, INV-17, P-08, LD-08, approved requirement "every uncertain upload outcome must be reconcilable before retrying"

## Context
The spec's diagram cannot express user pause, system suspension, process death, uncertain outcomes or in-flight cancellation. My first proposal used one 12-value enum. That mixes four different questions ("how far along is it", "is anything running right now", "did it fail and may it retry", "do we know what the provider holds"). Combinations multiply and invalid ones become reachable.

## Decision: four orthogonal dimensions plus guards

A `TransferJob` carries four small state values. One function, `apply(job, event) -> Result<Job, IllegalTransition>`, in `pcs-domain` is the only way to change them. A validity predicate rejects impossible combinations.

### Dimension 1: Lifecycle (coarse, owns termination)
| Value | Meaning | Terminal |
|---|---|---|
| `ACTIVE` | Not finished. Execution state and phase say more. | No |
| `COMPLETED` | Done and verified at the required level. | Yes |
| `FAILED` | Ended without success. Failure class says why. | Yes |
| `CANCELLED` | Ended by user cancellation after cleanup. | Yes |

### Dimension 2: Phase (progress, meaningful while `ACTIVE`)
`QUEUED` → `PREPARING` → `TRANSFERRING` → `VERIFYING` → (lifecycle becomes `COMPLETED`)

Phase never moves backward except through an explicit `RESTART` event (new attempt), which returns it to `QUEUED`.

### Dimension 3: Execution state (is anything running or held, meaningful while `ACTIVE`)
| Value | Meaning |
|---|---|
| `RUNNABLE` | Eligible for the scheduler. May be waiting for `next_attempt_at`, a free slot, or bandwidth. |
| `RUNNING` | A worker holds the lease and is working. |
| `PAUSED` | Held by the user. Only the user releases it. |
| `SUSPENDED(reason)` | Held by the system. Releases automatically when the reason clears. Reasons: `APP_BACKGROUNDED`, `NETWORK_LOST`, `NETWORK_POLICY` (Wi-Fi only, metered), `AUTH_REQUIRED`, `OS_TIME_LIMIT`, `POWER_SAVE`, `STORAGE_UNAVAILABLE`, `PROVIDER_DISABLED`. |
| `CANCELLING` | Cancel requested, workers stopping, cleanup running. |

### Dimension 4: Failure and retry classification
`failure = { class, error_code, attempt, max_attempts, next_attempt_at }` where `class` is one of:
`NONE`, `RETRYABLE`, `RATE_LIMITED(wait)`, `PERMANENT`, `EXHAUSTED`.

- `RETRYABLE` and `RATE_LIMITED` keep lifecycle `ACTIVE` with execution `RUNNABLE` and a future `next_attempt_at` (exponential backoff with jitter, never earlier than a rate-limit wait).
- `PERMANENT` and `EXHAUSTED` set lifecycle `FAILED`.
- "Retry" is an event, not a state. A user retry of a `FAILED` job creates a **new job** linked to the old one (`retry_of`), with a new attempt chain and an audit record. A `FAILED` job never reopens.

### Dimension 5: Remote outcome and reconciliation (only for jobs that can create or change remote state)
| `remote_outcome` | Meaning |
|---|---|
| `NOT_STARTED` | No provider call that could create remote state has been made. Retrying is safe. |
| `IN_FLIGHT` | A provider call that might create remote state is in progress or was interrupted. Outcome is unknown. |
| `CONFIRMED_PRESENT` | The provider holds the object (marker found or result recorded). |
| `CONFIRMED_ABSENT` | A reconciliation lookup completed and found nothing, after the settle delay. |
| `DUPLICATE_FOUND` | More than one object carries the marker. A conflict was opened. |

`reconciliation`: `NONE`, `REQUIRED`, `RUNNING`, `DONE`.

The five values are called "dimensions" for readability. Dimension 5 is the recovery/reconciliation state you asked to keep separate.

### Guards (cross-dimension rules, all tested)
| ID | Guard |
|---|---|
| G-1 | An upload job with `remote_outcome = IN_FLIGHT` has `reconciliation = REQUIRED`. It cannot enter `RUNNING`, cannot be `RESTART`ed, and cannot be re-queued for upload until `reconciliation = DONE`. This is the "reconcile before retry" rule. |
| G-2 | `COMPLETED` requires phase `VERIFYING` finished and `remote_outcome = CONFIRMED_PRESENT` (uploads), and the storage object recorded with a verification status (INV-07). |
| G-3 | Phase `TRANSFERRING` with execution `RUNNING` requires a live lease. A stale lease at startup triggers the recovery table below. |
| G-4 | `FAILED` with `PERMANENT` for an upload with `remote_outcome = IN_FLIGHT` is illegal. Reconcile first. |
| G-5 | `CANCELLING` of an upload with `remote_outcome = IN_FLIGHT` runs reconciliation first. Any remote object found is adopted into a `PENDING` storage object and flagged for the user. **Nothing is deleted automatically.** |
| G-6 | `max_attempts` exhaustion sets `EXHAUSTED` and lifecycle `FAILED`. No infinite retry. |
| G-7 | `PAUSED` is never cleared by a system event. `SUSPENDED` is never cleared by a user event except cancel. |
| G-8 | Size over provider limit is detected in `PREPARING` and sets `PERMANENT` before any bytes move (INV-27). |

### Valid combinations (summary)
| Lifecycle | Phase | Execution | Failure class | Remote outcome |
|---|---|---|---|---|
| ACTIVE | QUEUED | RUNNABLE, PAUSED, SUSPENDED | NONE, RETRYABLE, RATE_LIMITED | NOT_STARTED (uploads), any (downloads: n/a) |
| ACTIVE | PREPARING | RUNNING, SUSPENDED, PAUSED, CANCELLING | NONE | NOT_STARTED |
| ACTIVE | TRANSFERRING | RUNNING, SUSPENDED, PAUSED, CANCELLING | NONE | NOT_STARTED or IN_FLIGHT (uploads) |
| ACTIVE | VERIFYING | RUNNING, SUSPENDED, PAUSED, CANCELLING | NONE | CONFIRMED_PRESENT |
| ACTIVE | QUEUED | SUSPENDED/RUNNABLE | NONE | IN_FLIGHT with reconciliation REQUIRED or RUNNING |
| COMPLETED | VERIFYING (done) | – | NONE | CONFIRMED_PRESENT (uploads) |
| FAILED | any | – | PERMANENT, EXHAUSTED | NOT_STARTED, CONFIRMED_*, DUPLICATE_FOUND (never IN_FLIGHT) |
| CANCELLED | any | – | NONE | NOT_STARTED, CONFIRMED_*, DUPLICATE_FOUND |

Anything else is rejected by the validity predicate. A property test generates random events and asserts the predicate holds after each step.

### Events and effects (selected)
| Event | Effect |
|---|---|
| `Schedule` | RUNNABLE → RUNNING, lease acquired, phase QUEUED → PREPARING |
| `PreflightOk` | Intent committed (storage object `PENDING`, marker). Phase → TRANSFERRING |
| `ProviderBegan` (upload) | `remote_outcome = IN_FLIGHT` committed **before** the provider call starts |
| `ProviderStored` | Phase → VERIFYING, `remote_outcome = CONFIRMED_PRESENT` |
| `VerifyOk(level)` | Lifecycle → COMPLETED |
| `VerifyMismatch` | Lifecycle → FAILED (PERMANENT), conflict `REMOTE_HASH_MISMATCH`, nothing deleted |
| `ConnectionLost` | Download: EXECUTION → SUSPENDED(NETWORK_LOST), keep `.part` and offset. Upload: stays `IN_FLIGHT`, `reconciliation = REQUIRED`, execution SUSPENDED(NETWORK_LOST) |
| `AppBackgrounded`, `AppResumed`, `NetworkRestored`, `AuthRestored` | Set or clear SUSPENDED reasons. Clearing the last reason makes the job RUNNABLE |
| `ServiceTimeout` (Android) | SUSPENDED(OS_TIME_LIMIT), persist, stop within the OS deadline |
| `UserPause`, `UserResume` | PAUSED set or cleared |
| `UserCancel` | CANCELLING, guard G-5 for uploads |
| `ProviderRateLimited(wait)` | failure = RATE_LIMITED, `next_attempt_at ≥ now + wait`, concurrency reduced |
| `ProviderPermanent`, `ProviderQuotaOrSize` | failure = PERMANENT, lifecycle FAILED (guard G-4) |
| `ReconcileFound` | `remote_outcome = CONFIRMED_PRESENT`, reconciliation DONE, adopt object, phase VERIFYING |
| `ReconcileAbsent` | `remote_outcome = CONFIRMED_ABSENT`, reconciliation DONE. Next attempt reuses the **same marker** |
| `ReconcileDuplicate` | `DUPLICATE_FOUND`, conflict opened, job FAILED with the conflict id. Nothing deleted |
| `AttemptsExhausted` | failure = EXHAUSTED, lifecycle FAILED |
| `ProviderRejected` (M3.3) | A definite provider error ended an upload attempt that was marked `IN_FLIGHT`. By the contract (provider-contract CN-8) nothing was created, so `remote_outcome = NOT_STARTED`. The usual error event follows |
| `OutcomeUnknown` (M3.3) | `put` answered `PutOutcome::Unknown`. Job becomes RUNNABLE with `reconciliation = REQUIRED`, no lease. Guard G-1 then blocks scheduling until reconciled |
| `UserPause` from RUNNING (M3.3) | Decision E-6: the attempt stops and is refunded. Resume restarts from byte 0 (after reconciliation if the upload was in flight). `Suspend` from RUNNING refunds the attempt too |

Every transition is persisted with its event in `transfer_events` (append-only) for diagnostics and tests.

### Startup recovery (OS termination, crash, reboot)
Before the scheduler starts, jobs with `ACTIVE` lifecycle and an expired lease are recovered:

| Operation and state at crash | Recovery |
|---|---|
| Upload, `remote_outcome = NOT_STARTED` | Execution → RUNNABLE, phase → QUEUED. Temp files re-checked. |
| Upload, `remote_outcome = IN_FLIGHT` | `reconciliation = REQUIRED`. The reconciler runs `find_by_marker` first (guard G-1). |
| Upload, `CONFIRMED_PRESENT` but not verified | Phase VERIFYING, RUNNABLE |
| Download | Phase → QUEUED, resume the `.part` file if its length and checkpoint are valid, else delete it |
| Verify | RUNNABLE |
| Any operation, `CANCELLING` with a dead reconciler (M3.4) | Stays `CANCELLING`. The lease is dropped and `reconciliation` goes back to `REQUIRED`, so the reconciliation starts over and the cancellation ends after it (G-5) |
| `PAUSED`, `SUSPENDED` (no worker) | Untouched |

Which leases are stale (decision E-5): at **startup** every lease that the engine is not running itself is stale, because leases are per engine instance and no other instance can be alive on this database. During a **running** process only a lease that has expired is stale, and a job that this engine runs right now is never taken. Recovery changes job state only. It does not call a provider. The reconciliation that follows is an ordinary scheduler step, so a crash during recovery is harmless and recovery can be repeated.

Orphaned temp files are listed in `temp_paths_json` and removed by a cleanup pass.

### Duplicate-upload prevention (layers)
1. **Idempotency key** = `SHA-256(operation | asset_id | asset_version | destination_provider_id)`. A partial unique index allows one `ACTIVE` job per key.
2. **Existing-object check**: refuse a second upload of the same (asset, version) to the same provider unless the user chose "add another replica" (rule 9).
3. **Write-ahead intent**: the `PENDING` storage object and its marker are committed before the provider call. `remote_outcome = IN_FLIGHT` is committed before the call too.
4. **Marker in the remote object** (ADR-0013 for Telegram).
5. **Reconcile before retry** (guard G-1).
6. Residual duplicates are found at reconcile and become `REMOTE_DUPLICATE` conflicts. Nothing is deleted automatically.

For providers that cannot prove absence (Telegram search may be eventually consistent [UNVERIFIED]), `CONFIRMED_ABSENT` needs a settle delay and a second lookup. A small duplicate risk remains and is surfaced, never hidden.

## Platform execution model

The scheduler asks a `PlatformExecution` port what is allowed. It never assumes a background mechanism.

| Platform | Mechanism | Constraints |
|---|---|---|
| Windows, Linux, macOS | Process stays alive, tray or background mode | OS sleep acts as network loss plus a clock jump. Leases use monotonic time. |
| Android | User-initiated data transfer job for transfers the user starts and watches. Foreground service of type `dataSync` as an alternative. WorkManager for deferrable work under 10 minutes. | On Android 15 targets, `dataSync` is limited to 6 hours per 24 hours. Then `Service.onTimeout` runs and the service must stop within seconds. `BOOT_COMPLETED` receivers cannot start it. The timer resets when the user brings the app to the foreground. [verified from Android docs] The system may cancel and retry jobs. All of this maps to `SUSPENDED(OS_TIME_LIMIT)` or `APP_BACKGROUNDED`. |
| iOS | Foreground-first. A short grace period after backgrounding to persist state. System-scheduled background tasks have no guarantee. | [UNVERIFIED]. See the iOS test plan. System background URL sessions are for HTTP(S) tasks the system performs for the app. A TDLib MTProto connection is the app's own socket. **No assumption is made that URLSession background transfers apply to MTProto.** |

### iOS TDLib background test plan (separate real-device validation, AQ-14)
CI cannot validate any of this. It needs a physical iPhone, a test-DC account and an Apple developer account.

| # | Test | Question answered |
|---|---|---|
| iOS-1 | Start a 200 MB test-DC upload, background the app, and observe: socket state, bytes after 5 s, 30 s, 3 min | How long does TDLib keep transferring after backgrounding? |
| iOS-2 | Same with `beginBackgroundTask` around the transfer and record the expiration handler timing | Real grace period on the test device and iOS version |
| iOS-3 | Same with audio, VoIP or other background modes disabled (they are not to be used to keep the app alive; they would misrepresent the app to App Review) | Confirm the baseline without special modes |
| iOS-4 | Force-quit during upload, relaunch, run the reconcile path | Marker reconciliation works after termination |
| iOS-5 | Lock device with data protection class active, observe database access | Whether the catalog or TDLib database is unreadable while locked and what the app does |
| iOS-6 | Deferred work through a `BGProcessingTask` (scheduling, actual run times over 24 hours, charging and network constraints) | Whether deferred resume is practically useful |
| iOS-7 | Low-power mode and cellular-restricted settings | Policy handling |

Results go to an iOS section in this ADR. Until then the product statement is: "On iOS, large transfers continue only while the app is in the foreground."

## Alternatives considered
- One large enum (my first proposal): rejected by you, for the combinatorial reason above.
- Treat suspension as failure: floods retry counters and breaks the "no retry forever" rule.
- Rely on TDLib's own resume for correctness: cross-restart behavior is unproven (AS-02).
- Run transfers in the Flutter layer: violates INV-17.

## Consequences
- Positive: each dimension has few values and a small transition function. Illegal combinations are testable. Reconcile-before-retry is a structural guard, not a convention.
- Negative: more fields on the job row, a validity predicate to maintain, and `transfer_events` storage.
- Risk: reconciliation relies on provider search quality (R-08).

## Validation
- Per-dimension transition tables as fixtures, plus the guard tests G-1 to G-8.
- Model-based test: random event sequences with the validity predicate checked after each event.
- Failpoint kill tests at every step of upload (testing-strategy fault matrix #2).
- Android device tests: background mid-transfer, enable the data sync timeout with `adb shell am compat enable FGS_INTRODUCE_TIME_LIMITS <package>`, and verify the `onTimeout` handling.
- iOS device tests as above.
- S-04: marker search reliability, cross-restart resume, whether TDLib can cancel an in-flight upload cleanly.

## Open questions
- The settle delay for marker search.
- The default `max_attempts` and backoff constants (propose 8 attempts, base 5 s, factor 2, cap 15 min, 20 percent jitter).
- iOS results.
