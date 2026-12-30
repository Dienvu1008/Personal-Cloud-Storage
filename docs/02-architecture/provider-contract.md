# Storage Provider Contract v1 (C-1, as modified by you)

Status: **Final draft for M2.** Implements your C-1 decision. Code follows only after the C-3 dependency list is approved. It refines architecture.md section 6 and replaces the synchronous `StorageProvider` trait currently in `pcs-ports`.

## 1. Layering of execution models (your C-1 decision)

| Layer | Execution model | Why |
|---|---|---|
| Domain rules, state transitions (`pcs-domain`) | **Synchronous, deterministic, pure** | Testable without any executor. `TransferJob::apply` stays a pure function |
| SQLite repositories (`pcs-ports` repos, `pcs-infra-sqlite`) | **Synchronous**, short operations only | One writer, short transactions (INV-12, INV-30). Never held across a provider call |
| Storage provider operations (`pcs-ports::StorageProvider`) | **Asynchronous** (returns futures) | Potentially long-running I/O: copying, hashing, listing, network for future providers |
| Transfer orchestration (`pcs-application`, M3) | Async. **Owns** cancellation, progress, checkpointing, retries and concurrency | Providers do one operation. Policy lives in one place |
| Executor | **Not chosen by domain, ports, application or infrastructure.** Chosen at the composition root (`pcs-core-api`, M5) | No runtime leaks into lower layers |

## 2. Runtime independence

- Futures are expressed with the standard library only: `core::future::Future`, `core::pin::Pin`, `core::task::{Context, Poll, Waker}`.
- `pcs-ports` defines `pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;` so the trait stays object-safe (`Arc<dyn StorageProvider>`), which native `async fn` in traits is not.
- **No** `tokio`, `async-std`, `smol`, `futures` or `async-trait` in `pcs-domain`, `pcs-ports`, `pcs-application` or any `pcs-infra-*` crate. A new `arch-lint` rule R7 enforces this (with tests).
- Every returned future is `Send`, so any multi-threaded executor can drive it later.
- Futures must not require a timer or reactor. A provider that needs to wait (for example a future rate-limited provider) reports `RateLimited { wait_ms }` and lets orchestration schedule the retry.

## 3. Trait

Directory scanning for imports is **not** part of this trait. It is a separate port, `pcs_ports::DirectoryScan` (D-1), implemented only by providers with a browsable directory (Local Disk user-directory roots). See local-disk-provider.md section 7.

```rust
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type PResult<T> = Result<T, ProviderError>;

pub trait StorageProvider: Send + Sync {
    /// Static facts. Synchronous and cheap.
    fn descriptor(&self) -> ProviderDescriptor;
    /// Pure parse and validation of a locator. Synchronous, no I/O.
    fn validate_locator(&self, locator: &ProviderLocator) -> PResult<()>;

    /// May touch the file system (for example free space), so it is async.
    fn capabilities(&self) -> BoxFuture<'_, PResult<ProviderCapabilities>>;

    fn list_objects(&self, req: ListRequest, ctx: OpContext) -> BoxFuture<'_, PResult<ProviderPage>>;
    fn object_metadata(&self, locator: ProviderLocator, ctx: OpContext) -> BoxFuture<'_, PResult<ProviderObjectMetadata>>;
    fn find_by_marker(&self, marker: String, ctx: OpContext) -> BoxFuture<'_, PResult<Vec<ProviderObjectMetadata>>>;

    /// Store bytes from a local source file as a new object.
    fn put(&self, req: PutRequest, ctx: OpContext) -> BoxFuture<'_, PResult<PutOutcome>>;
    /// Write the object's bytes to a temporary file chosen by the caller. The caller verifies and renames.
    fn get(&self, req: GetRequest, ctx: OpContext) -> BoxFuture<'_, PResult<GetOutcome>>;
    fn verify(&self, locator: ProviderLocator, level: VerifyLevel, ctx: OpContext) -> BoxFuture<'_, PResult<VerificationReport>>;

    /// Logical-to-physical separation (C-5): physical removal is two steps, trash then purge.
    fn trash(&self, locator: ProviderLocator, ctx: OpContext) -> BoxFuture<'_, PResult<TrashOutcome>>;
    fn restore(&self, trash: TrashRef, ctx: OpContext) -> BoxFuture<'_, PResult<RestoreOutcome>>;
    fn list_trash(&self, ctx: OpContext) -> BoxFuture<'_, PResult<Vec<TrashItem>>>;
    /// Permanent removal. Requires an explicit confirmation value that names the item.
    fn purge(&self, confirmation: PurgeConfirmation, ctx: OpContext) -> BoxFuture<'_, PResult<PurgeOutcome>>;
}
```

Design rules:

1. **Arguments are owned** (`ProviderLocator`, `OpContext` by value), so futures borrow only `&self`. This avoids lifetime coupling between the caller's stack and the future.
2. `delete` from the earlier draft is **removed**. Physical deletion is `trash` followed by an explicitly confirmed `purge` (C-5). A provider without a trash concept declares `capabilities.trash = false`, and orchestration then requires purge confirmation directly.
3. `PurgeConfirmation` can only be constructed by the application layer after the last-copy check (INV-11, implemented in M3). In M2 the type exists and tests construct it deliberately.
4. Providers never decide retries, never sleep, never spawn unbounded work.

## 4. Operation context

```rust
pub struct OpContext {
    pub op_id: String,              // correlation id for logs and events
    pub idempotency_key: String,
    pub cancel: CancelToken,        // cooperative, std-only (AtomicBool)
    pub progress: Option<Arc<dyn ProgressSink>>,
    pub failpoints: Arc<dyn Failpoints>, // NoFailpoints in production
}
```

## 5. Cancellation semantics

| Rule | Requirement |
|---|---|
| CN-1 | Cancellation is cooperative. Providers check `ctx.cancel` before starting and at every chunk boundary (at most 1 MiB of I/O between checks). |
| CN-2 | **Dropping a provider future requests cancellation.** The future's `Drop` sets its token, and the background work stops at the next check. |
| CN-3 | A cancelled `put` leaves **no** visible object: only provider-owned temporary files, which are removed during cancellation or by the next recovery scan. |
| CN-4 | **A provider never returns `Cancelled` after its commit point.** If the object became visible (the final rename completed), the result is `Stored`. If the provider cannot tell, the result is `PutOutcome::Unknown` (orchestration must reconcile, ADR-0011 guard G-1). |
| CN-5 | A cancelled `get` leaves at most a partial temporary file at the caller's path. The caller deletes it. It is never renamed into place (INV-09). |
| CN-6 | `trash`, `restore` and `purge` are short and transactional. Once started they run to a consistent state (journaled, see local-disk-provider.md) before honoring cancellation. |
| CN-8 | **An `Err` from `put` is definite: nothing was created.** Only `PutOutcome::Unknown` means "maybe created". An adapter that cannot tell (a timeout after the request was sent, a lost connection after the last byte) must return `Unknown`, never `Err`. The engine relies on this to clear the in-flight mark after an `Err` (ADR-0011 `ProviderRejected`). Telegram adapters must map every ambiguous failure to `Unknown` |

## 6. Progress, checkpoints and resume

| Concern | Contract |
|---|---|
| Progress | `ProgressSink::report(done, total)` is synchronous and must not block. Providers call it at most once per MiB or per 250 ms, whichever comes later. Orchestration coalesces and persists at a bounded rate (ADR-0011). |
| Checkpoints | `ProgressSink::checkpoint(ResumeToken)` is called only by providers that declare `resumable_put` or `resumable_get`. Orchestration persists tokens. |
| Resume | `PutRequest.resume` and `GetRequest.resume` carry an optional `ResumeToken`. A provider that does not support resume rejects a token with `Unsupported`. |
| Local Disk in M2 | Declares **no** resume support. An interrupted transfer restarts from zero after its temporary file is cleaned. This keeps M2 small and is honest in the capabilities. |

## 7. Concurrency

| Rule | Requirement |
|---|---|
| CC-1 | Orchestration limits concurrent operations per provider (M3). |
| CC-2 | A provider that executes blocking I/O does so on a **bounded** worker pool it owns. Local Disk: a fixed number of worker threads (default 4, configurable) and a bounded queue (default 64). |
| CC-3 | When the queue is full, the submitting future stays `Pending` and is woken when space frees. No work is dropped and no unbounded buffer grows (rule 6). |
| CC-4 | Workers stop when the provider is dropped. Pending futures then complete with `ProviderError::Unavailable`. |

## 8. Outcomes and errors

`PutOutcome::{Stored { locator, stored_size, payload_hash }, Unknown}`. `GetOutcome { size, payload_hash }`.

`ProviderError` adds two variants to the current set: `InsufficientSpace { needed, available }` and `Collision(String)` (a name or trash slot already taken; never resolved by overwriting). Error classes map to transfer failure classes in M3: `Retryable`, `RateLimited` (retry later), `Io` (retry), `InsufficientSpace` (retryable after user action), `Permanent`, `TooLarge`, `NotFound`, `Collision`, `Unsupported` (permanent), `AuthRequired` (suspend), `Cancelled`, `Unavailable`.

## 9. Testing strategy for the async contract

| # | Test | How, without a runtime |
|---|---|---|
| AT-1 | Executor-free test harness | `pcs-testkit::block_on` (std only: a `Waker` from `std::task::Wake` that unparks the test thread). About 20 lines. No external crate |
| AT-2 | Contract suite | One generic suite run against every implementation (`LocalDisk` managed root, `LocalDisk` user directory, `FakeProvider`): put/get/verify round trip, metadata, listing pagination, find_by_marker, trash/restore/purge, locator validation, errors |
| AT-3 | Fake provider | `pcs-testkit::FakeProvider`: in-memory, scripted faults (fail at byte N, return `Unknown`, rate limit, collision), gated steps for deterministic interleavings. No timers |
| AT-4 | Cancellation | Cancel before start. Cancel mid-transfer using a gated source. Drop the future mid-transfer. Cancel after commit returns `Stored` (CN-4). Afterwards: no visible object, temp cleaned |
| AT-5 | Bounded pool | Submit more operations than workers plus queue. Assert active workers never exceed the bound, queued futures make progress, all complete |
| AT-6 | Wakeups | A test waker counts wake calls. A pending future is woken exactly when its work completes (no busy polling, no lost wakeups) |
| AT-7 | Send and object safety | Compile-time assertions: `Arc<dyn StorageProvider>`, returned futures are `Send` |
| AT-8 | Crash simulation | Failpoints at each step of put and trash return `Crash`. A new provider instance runs its recovery scan. Assertions on visible state |
| AT-9 | Runtime ban | `arch-lint` R7 synthetic tests: a runtime crate in a protected or infra crate fails the lint |

## 10. Ports added around the provider contract (M3.0)

These are not part of `StorageProvider`. They are separate ports in `pcs-ports`, so no provider has to implement them.

| Port | Purpose | Implementations |
|---|---|---|
| `LocalFiles` | Hash a source file, publish a file without replacing, remove a temporary file, read a length. The application has no file-system code and no hashing crate | `LocalDiskFiles` (SHA-256, bounded worker pool, no-replace hard-link publication). `FakeLocalFiles` (test digest, same as `FakeProvider`) |
| `Diagnostics` | Structured events whose values can only be numbers, flags, opaque ids or compile-time codes. A path, a name, a secret or an OS message cannot be passed (INV-14) | `NoDiagnostics`. `MemoryDiagnostics` (tests) |
| `PlatformExecution` | The restrictions the platform imposes now, as a bit set of suspend reasons | `AlwaysAllowed` (desktop). `ScriptedExecution` (tests) |

**Hashes must agree between the two halves of a pair.** `LocalFiles::hash_file` returns the digest that the paired provider reports as `payload_hash` for the same bytes. `LocalDiskFiles` pairs with Local Disk (SHA-256). `FakeLocalFiles` pairs with `FakeProvider`, whose digest is not SHA-256 (the fake has no SHA-256, because `sha2` is approved for Local Disk only). Mixing the two would make every comparison fail.

Production `Clock` (`SystemClock`) and `IdGenerator` (`UuidV7Generator`, RFC 9562 layout built by hand, strictly increasing even if the clock stands still or jumps back) live in `pcs-core-api`, the composition root.
