# ADR-0011: Transfer state machine, mobile background execution and duplicate-upload prevention

Status: Proposed (AQ-06)
Locked decisions touched: INV-07, INV-08, INV-09, INV-17, LD-08, P-08, spec §13

## Context
The spec's diagram has `QUEUED → PREPARING → TRANSFERRING → VERIFYING → COMPLETED`, a `FAILED` branch with `RETRYABLE` or `PERMANENT`, and a `RETRY` that appears as a state. It does not describe user pause, system suspension, process death, uncertain outcomes or cancellation in flight. You asked for explicit transitions for suspension, OS termination, network interruption, restart, resumption and duplicate-upload prevention, without assuming desktop background capabilities on mobile.

## Decision

### States
| State | Meaning | Terminal |
|---|---|---|
| `QUEUED` | Waiting for the scheduler. Includes jobs waiting for `next_attempt_at`. | No |
| `PREPARING` | Pre-flight: size limit (INV-27), disk space, source readable, hashing, encryption to temp, intent written. | No |
| `TRANSFERRING` | Bytes moving to or from the provider. | No |
| `VERIFYING` | Verifying the result at the required level. | No |
| `COMPLETED` | Verified and recorded. | Yes |
| `PAUSED` | The user paused. Stays until the user resumes. | No |
| `SUSPENDED` | The system or environment stopped the job (app suspended, network lost, no allowed network, OS limit reached). Resumes automatically. | No |
| `OUTCOME_UNKNOWN` | An upload may or may not have reached the provider. Needs reconcile before any retry. | No |
| `FAILED_RETRYABLE` | Failed with a retryable class. Has `next_attempt_at` (exponential backoff with jitter). | No |
| `FAILED_PERMANENT` | Failed with a permanent class, or retries exhausted. | Yes |
| `CANCELLING` | Cancel requested. Stopping workers and cleaning up. | No |
| `CANCELLED` | Cancelled and cleaned up. | Yes |

`RETRY` is an event, not a state. It moves `FAILED_RETRYABLE` to `QUEUED`.

### Transition table
| From | Event | To | Notes |
|---|---|---|---|
| `QUEUED` | scheduler selects, lease acquired | `PREPARING` | Concurrency and bandwidth limits apply. |
| `PREPARING` | pre-flight ok, intent written | `TRANSFERRING` | Intent: `StorageObject(PENDING)` plus marker are committed first. |
| `PREPARING` | size over limit, source missing, unsupported | `FAILED_PERMANENT` | INV-27. |
| `PREPARING` | transient I/O error | `FAILED_RETRYABLE` | |
| `TRANSFERRING` | provider reports stored | `VERIFYING` | Not yet verified (INV-07). |
| `TRANSFERRING` | download complete | `VERIFYING` | Temp file still not exposed (INV-09). |
| `TRANSFERRING` | connection lost, timeout, or process crash **during upload** | `OUTCOME_UNKNOWN` | |
| `TRANSFERRING` | network lost, download | `SUSPENDED` | Keep the `.part` file and the byte offset. |
| `TRANSFERRING` | app suspending (mobile), upload | `SUSPENDED` if the provider accepted a cancellation cleanly, else `OUTCOME_UNKNOWN` | |
| `TRANSFERRING` | provider error class `RateLimited{wait}` | `FAILED_RETRYABLE` | `next_attempt_at ≥ now + wait`. Reduce concurrency. |
| `TRANSFERRING` | provider error class `Permanent`, `QuotaOrSize` | `FAILED_PERMANENT` | |
| `TRANSFERRING` | provider error class `AuthRequired` | `SUSPENDED` | Resumes when the provider reconnects. |
| `TRANSFERRING` | user pause | `PAUSED` | Only if the provider supports pause. Otherwise cancel-and-resume via the byte offset where possible. |
| `VERIFYING` | verification meets policy level | `COMPLETED` | Storage object becomes `PRESENT`, with its verification status. |
| `VERIFYING` | hash mismatch | `FAILED_PERMANENT` | Conflict `REMOTE_HASH_MISMATCH`. The object becomes `FAILED`. Nothing is deleted. |
| `VERIFYING` | transient error | `FAILED_RETRYABLE` | |
| `OUTCOME_UNKNOWN` | marker found at the provider | `VERIFYING` | The remote object is adopted into the existing `PENDING` storage object. |
| `OUTCOME_UNKNOWN` | marker search finished, none found, after the settle delay | `QUEUED` | Retry with the **same marker**. A later duplicate becomes a conflict, not a deletion. |
| `OUTCOME_UNKNOWN` | provider unreachable | stays | Waiting for connectivity. Shown as "checking". |
| `SUSPENDED` | resume trigger (foreground, network back, auth restored) | `QUEUED` | Pre-flight runs again. A download resumes from its offset. |
| `PAUSED` | user resume | `QUEUED` | |
| `FAILED_RETRYABLE` | `next_attempt_at` reached, `attempt < max_attempts` | `QUEUED` | |
| `FAILED_RETRYABLE` | attempts exhausted | `FAILED_PERMANENT` | INV: no retry forever. |
| `FAILED_PERMANENT` | user "retry" | `QUEUED` as a **new attempt chain** | Resets `attempt`. Recorded in `audit_events`. |
| any non-terminal | user cancel | `CANCELLING` | If an upload may have started, run reconcile first and let the user decide about any remote object. No automatic remote deletion. |
| `CANCELLING` | cleanup done | `CANCELLED` | Temp files removed. Original untouched. |

Every transition is a function in `pcs-domain` returning `Result<State, IllegalTransition>`. The transition table is a test fixture (testing-strategy §4).

### Startup recovery (OS termination, crash, reboot)
At startup, before the scheduler runs, the engine scans for jobs in `PREPARING`, `TRANSFERRING` or `VERIFYING` whose lease expired:

| Operation | Recovery action |
|---|---|
| Upload with `PENDING` object | → `OUTCOME_UNKNOWN`. Reconcile through the marker. |
| Upload where intent was never written | → `QUEUED`. Nothing to reconcile. |
| Download | → `QUEUED`. The `.part` file is resumed if its length and checkpoint are valid, else deleted. |
| Verify | → `QUEUED`. |
| Any job whose temp files are missing | Recreated or restarted. |

Orphaned temp files are listed in `temp_paths_json` and deleted by a cleanup pass.

### Duplicate-upload prevention (layers)
1. **Idempotency key** = `SHA-256(operation | asset_id | asset_version | destination_provider_id)`. A partial unique index allows only one active job per key.
2. **Existing-object check**: a second upload of the same (asset, version) to the same provider is rejected unless the user explicitly chose "add another replica" (rule 9: no implicit replication).
3. **Write-ahead intent**: the `PENDING` storage object and its marker are committed before the first provider call.
4. **Marker in the remote object**: the marker (an opaque token) travels with the upload (for Telegram, in the caption; see ADR-0013).
5. **Reconcile before retry**: after `OUTCOME_UNKNOWN`, `find_by_marker` runs before any new upload.
6. **Duplicates that still occur** (for example the provider accepted two uploads) are detected at reconcile and become `REMOTE_DUPLICATE` conflicts. Nothing is deleted automatically.

For providers that cannot prove absence (Telegram search is eventually consistent [UNVERIFIED]), the "none found" decision includes a settle delay and a second search. A residual duplicate risk is accepted, surfaced and recoverable.

### Lifecycle events and the engine
| Event | Source | Engine response |
|---|---|---|
| `AppSuspending` | Mobile lifecycle (iOS `willResignActive`, Android `onStop` without a foreground service) | Persist progress. Move upload jobs to `SUSPENDED` or `OUTCOME_UNKNOWN` as above, within the grace window. |
| `AppResumed` | Foreground | Wake the scheduler. `SUSPENDED` → `QUEUED`. |
| `NetworkLost`, `NetworkRestored` | Platform connectivity + TDLib connection state | Suspend and resume. Respect "Wi-Fi only" and metered-network settings. |
| `ProcessKilled` | Nothing (not observable) | Handled by the startup recovery above. The design assumes this can happen at any instruction. |
| `PowerSaveOrDozeEntered` | Android | Treat as network and CPU loss. |
| `ServiceTimeout` | Android `Service.onTimeout` (data sync limit) | `SUSPENDED` for active jobs, then `stopSelf()` within the few seconds the OS allows. |
| `SystemSleep`, `SystemResume` | Desktop | Network lost and restored. The clock may jump. Leases use monotonic time. |
| `ShutdownRequested` | Desktop | Graceful suspend. Bounded wait. |

### Platform execution model

| Platform | Primary mechanism | Constraints and behavior |
|---|---|---|
| Windows, Linux, macOS (desktop) | The core process stays alive, with a tray or background mode | OS sleep is the main interruption. No special assumption beyond it. |
| Android | **User-initiated data transfer job** for transfers the user starts and watches (documented by Android as the right tool for uploads and downloads the user starts, with a progress notification). **Foreground service of type `dataSync`** as the alternative. **WorkManager** for deferrable work of less than 10 minutes. | On Android 15 targets, `dataSync` services are limited to 6 hours in a 24-hour window, after which `Service.onTimeout` runs and the service must stop within seconds. `BOOT_COMPLETED` receivers cannot start them. The timer resets when the user brings the app to the foreground. [Verified from Android documentation.] A job may be cancelled and retried by the system. The design treats this as `SUSPENDED` and resumes. |
| iOS | Foreground-first. Short background grace window to persist state. Deferred work in system-scheduled background tasks with no guarantee. | [UNVERIFIED, Apple documentation could not be retrieved.] MTProto connections are not expected to survive suspension. System background URL sessions apply to HTTP transfers and not to TDLib. Large transfers on iOS need the app to stay in the foreground, and the UI says so. Confirm in the iOS spike. |

The core never assumes a background mechanism exists. Capabilities are exposed by a `PlatformExecution` port (`can_run_in_background`, `max_background_duration`, `requires_user_visible_progress`). The scheduler reads it.

### Persistence
- Job state transitions are committed before side effects whenever possible (intent first).
- Progress is persisted at a bounded rate (for example at most once per second or per 1 percent).
- Leases use monotonic ticks plus a generation number, and expire after a configurable timeout (default 60 s, heartbeat every 15 s).

## Alternatives considered
- Keep the spec diagram and add exceptions: cannot express crash recovery or suspension without an implicit state.
- Treat suspension as a failure: floods retry counters and breaks the "no retry forever" rule.
- Rely on the provider's own resume (TDLib) for correctness: cross-restart behavior is unproven (AS-02).
- Do the transfers in the Flutter layer: violates INV-17.

## Consequences
- Positive: crash safety is a property of the design. Mobile limits are handled as normal states.
- Negative: more states and tests. Reconciliation depends on provider search, which is the least certain piece (R-08).

## Validation
- Transition-table test and model-based tests (testing-strategy §4).
- Failpoint kill tests at each step (fault matrix #2).
- Android device tests: background an app mid-transfer, enable the data sync timeout via `adb shell am compat enable FGS_INTRODUCE_TIME_LIMITS <package>`, observe `onTimeout` handling, and resume.
- S-04: marker search reliability and cross-restart resume on test DCs.

## Open questions
- Can TDLib cancel an in-flight upload cleanly so that the app can enter `SUSPENDED` instead of `OUTCOME_UNKNOWN`?
- The settle delay for marker search.
- iOS background behavior.
