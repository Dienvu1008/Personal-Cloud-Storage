# Architecture

Status: proposed. Items marked LOCKED come from the specification or your instructions. Everything else is a proposal backed by an ADR.

## 1. Principles applied

Provider independence, local-first, deterministic Rust core, explicit state machines, no silent data loss (LD-01). The domain knows nothing about Telegram, TDLib, SQLite or the filesystem.

## 2. Layers and crates

```text
┌──────────────────────────── Flutter / Dart (Presentation) ───────────────────────────┐
│ Screens, navigation, previews, preferences. Holds view state only.                   │
└──────────────────────────────────────┬───────────────────────────────────────────────┘
                                       │  flutter_rust_bridge (commands, queries, event streams)
┌──────────────────────────────────────▼───────────────────────────────────────────────┐
│ pcs-core-api   FFI facade: DTOs, command handling, event fan-out. No logic.          │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ pcs-application   Use cases, transfer engine, cache manager, reconciler, scheduler  │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ pcs-ports   Async traits: StorageProvider, repositories, KeyStore, Clock, Previewer  │
├──────────────────────────────────────────────────────────────────────────────────────┤
│ pcs-domain   Entities, value objects, state machines, invariants. Pure Rust.         │
└──────────────────────────────────────────────────────────────────────────────────────┘
             ▲ implemented by (infrastructure; depends on ports and domain only)
 pcs-infra-sqlite   pcs-infra-localdisk   pcs-infra-telegram (+ pcs-tdjson)
 pcs-infra-crypto   pcs-infra-keystore    pcs-infra-preview   pcs-infra-fs
```

| Crate | May depend on | Must not depend on |
|---|---|---|
| `pcs-domain` | `uuid`, `thiserror`, `serde` (derive only), `time` or `chrono` | tokio, sqlx/rusqlite, tdjson, any I/O crate |
| `pcs-ports` | `pcs-domain`, `async-trait`, `tokio-util` (cancellation) | any infra crate |
| `pcs-application` | `pcs-domain`, `pcs-ports`, `tokio`, `tracing` | any infra crate, FRB |
| `pcs-infra-*` | domain, ports, their own native libraries | `pcs-application`, other infra crates (exception: `pcs-infra-telegram` → `pcs-tdjson`) |
| `pcs-core-api` | application, all infra crates (composition root) | – |
| `pcs-testkit` | domain, ports | production binaries |

The rule is machine-checked (ADR-0002, INV-01). The composition root is the only place that knows every concrete type.

## 3. Bounded contexts to modules

| Context (spec §6) | Home | Notes |
|---|---|---|
| Identity & Account | `pcs-domain::identity`, use cases in application | Owner, Account (ADR-0014) |
| File Catalog | `pcs-domain::catalog` | FileAsset, StorageObject |
| Virtual Filesystem | `pcs-domain::vfs` | Folder tree, `FileEntry` (catalog nodes), delete planner |
| Storage Providers | `pcs-ports::provider` and `pcs-infra-*` | Contract, capabilities |
| Transfer Engine | `pcs-domain::transfer` (state machine), `pcs-application::transfer` (orchestration) | |
| Cache Manager | `pcs-domain::cache` (policy), `pcs-application::cache` | |
| Synchronization | `pcs-application::reconcile` | Remote reconciliation only (LD-10) |
| Security & Vault | `pcs-domain::security` (envelope, key types), `pcs-infra-crypto`, `pcs-infra-keystore` | |
| Search & Indexing | `pcs-application::search`, `pcs-infra-sqlite` (FTS5) | |
| Recovery & Diagnostics | `pcs-application::recovery` | Manifest, integrity scan |

No `StorageManager`. Each context exposes a narrow interface to the others through application services.

## 4. Process and threading model

```text
Process (one per app instance)
├─ Flutter engine / Dart isolates          (optional at runtime: INV-28)
├─ Rust core
│   ├─ Tokio multi-thread runtime          async orchestration, bounded worker pools
│   ├─ DB writer                           single logical writer (access layer per ADR-0005, undecided)
│   ├─ DB reader pool                      N read-only connections (WAL)
│   ├─ TDLib receive thread                blocking td_receive loop, forwards to a bounded channel
│   ├─ Hashing / encryption workers        spawn_blocking, bounded
│   └─ Preview workers                     bounded, lowest priority
└─ TDLib (in process, libtdjson)
```

Rules:

- All long work runs in the core. Dart never blocks on I/O, and the core never calls into Dart to get a decision.
- Every queue has a bound and an overflow policy (rule 6, rule 20).
- Cancellation uses `CancellationToken` passed into every provider and worker call.
- TDLib runs in process. A crash in TDLib crashes the process. Out-of-process isolation is desktop-only and deferred (ADR-0004).

## 5. Flutter–Rust boundary (ADR-0003)

| Concern | Design |
|---|---|
| Tool | `flutter_rust_bridge` 2.13.0 (stable on crates.io at review time). Dart package pinned to the same version. |
| Surface | Only `pcs-core-api` is annotated. Domain types never cross the boundary. DTOs are separate, versioned, and flat. |
| Commands | Idempotent, carry a `command_id` (UUID). The core deduplicates repeated ids. Destructive commands carry a `Confirmation`. |
| Queries | Paginated with keyset cursors. Never return an unbounded list. |
| Events | A single ordered stream with a monotonic `event_seq`. The UI can request a resync from a sequence number. Events are hints. The UI re-queries to get truth. |
| Lifecycle | `core_start(config)` and `core_shutdown()` are separate from the UI. On Android, the core can start from a foreground service or a worker with no Activity. |
| Errors | Stable error codes with a message key. No Rust panic crosses the boundary. A panic hook converts panics into a fatal-error event and a clean shutdown. |
| Fallback | If S-02 shows FRB cannot support a core that outlives the engine, use a small hand-written C ABI for lifecycle and keep FRB for queries and events. |

## 6. Provider contract (refinement of spec §8)

> **Superseded for implementation by [provider-contract.md](provider-contract.md) (C-1, as modified by you).** Provider operations are asynchronous and runtime-independent (std futures only). Domain rules and short repository operations stay synchronous. Physical deletion is `trash` plus a confirmed `purge`. The sketch below is kept for history.

```rust
#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn descriptor(&self) -> &ProviderDescriptor;               // type, schema version of locators
    async fn capabilities(&self) -> Result<ProviderCapabilities, ProviderError>;
    fn validate_locator(&self, loc: &ProviderLocator) -> Result<(), ProviderError>;

    async fn list_objects(&self, cursor: Option<ProviderCursor>, ctx: &OpContext)
        -> Result<ProviderPage, ProviderError>;
    async fn get_object_metadata(&self, loc: &ProviderLocator, ctx: &OpContext)
        -> Result<ProviderObjectMetadata, ProviderError>;

    async fn upload(&self, req: UploadRequest, ctx: &OpContext)
        -> Result<UploadOutcome, ProviderError>;              // outcome includes Unknown
    async fn download(&self, req: DownloadRequest, ctx: &OpContext)
        -> Result<DownloadOutcome, ProviderError>;
    async fn delete(&self, loc: &ProviderLocator, ctx: &OpContext)
        -> Result<DeleteOutcome, ProviderError>;
    async fn verify(&self, loc: &ProviderLocator, level: VerifyLevel, ctx: &OpContext)
        -> Result<VerificationReport, ProviderError>;
    async fn find_by_marker(&self, marker: &IntentMarker, ctx: &OpContext)
        -> Result<Vec<ProviderObjectMetadata>, ProviderError>;     // reconcile after unknown outcome
}
```

`OpContext` carries a `CancellationToken`, a `ProgressSink` (bounded), a deadline, the idempotency key and a trace id.

Key points:

- `ProviderLocator` is an opaque, versioned byte blob owned by the adapter (INV-24).
- `UploadOutcome` is one of `Stored`, `Unknown`. `Unknown` triggers reconciliation. It is never retried blindly.
- `ProviderError` has a class: `Retryable { after }`, `RateLimited { wait }`, `Permanent`, `AuthRequired`, `Unsupported`, `NotFound`, `QuotaOrSize { limit }`. The transfer engine maps classes to state transitions.
- `ProviderCapabilities` (no defaults): `max_object_size` (runtime value or `Unknown`), `range_download`, `resumable_upload`, `remote_delete`, `remote_metadata`, `provider_content_hash` (algorithm or none), `native_versioning`, `streaming`, `list_objects`, `find_by_marker`.
- Telegram's capabilities are computed at runtime from account state and TDLib configuration, not constants.

## 7. Transfer engine (summary; details in ADR-0011)

- State lives in SQLite. The engine is a scheduler over `transfer_jobs`. A job carries separate lifecycle, phase, execution, failure and remote-outcome/reconciliation values, with guard rules between them. An upload with an unknown remote outcome cannot be retried until it is reconciled.
- Workers hold a lease. A stale lease at startup means the job is recovered.
- Write-ahead intent: the `StorageObject` row (`PENDING`) and an `IntentMarker` exist before the provider call.
- After `Unknown`, the engine calls `find_by_marker` before any retry.
- Mobile suspension moves jobs to `SUSPENDED`. Resume is automatic when the app returns to a running state.

## 8. Cache (L1/L2/L3)

- L1 metadata is SQLite itself. It is not a separate store.
- L2 preview and L3 content live under an app-owned cache root. Entries are indexed in `cache_entries`.
- L3 downloads follow: provider download to `*.part` in the cache's temp dir, then verify, then fsync, then atomic rename, then a `cache_entries` row.
- TDLib's own file cache is treated as scratch: the file is moved into L3 and deleted from TDLib after verification (F-12).
- For encrypted objects, previews are generated locally after decryption. Temp plaintext, cache protection and cleanup follow ADR-0017.
- Eviction touches only cache rows and cache files. Pinned entries are skipped (INV-06).

## 9. Reconciliation (ADR-0016)

- Initial remote indexing is paginated with a persisted cursor. It writes in small transactions.
- Incremental updates arrive as provider events and are stored in `remote_events` first, then applied. A periodic full-range reconcile covers missed updates.
- Differences become `conflicts` records. Automatic resolution is limited to non-destructive cases. No automatic deletion.

## 10. Security (see security-model.md)

- Credentials, the DB key and the master key live in the OS secure store.
- Encryption happens in the core before data reaches a provider.
- Logs pass through a redaction layer.

## 11. Observability

`tracing` with structured spans per operation: `op_id`, `job_id`, `asset_id`, `provider_id`. A redaction layer drops or masks denylisted fields. Optional local, size-capped log files. No network telemetry.

## 12. Repository layout (proposed, created in Phase 01)

```text
/crates/pcs-domain  pcs-ports  pcs-application  pcs-core-api  pcs-testkit
/crates/pcs-infra-sqlite  pcs-infra-localdisk  pcs-infra-telegram  pcs-tdjson
/crates/pcs-infra-crypto  pcs-infra-keystore  pcs-infra-preview  pcs-infra-fs
/app            Flutter project (platform folders: windows, android, linux, macos, ios)
/native/tdlib   Pinned TDLib version file, per-platform build scripts, checksums (no binaries committed)
/tools          architecture lint, benchmark data generators, fault-injection harness
/docs           This documentation and ADRs
/.github        CI workflows
```

## 13. Extensibility: future providers and multipart storage

- A new provider is a new `pcs-infra-*` crate implementing the contract. No domain change.
- The domain separates **content** (`FileAsset`), **location** (`FileEntry`) and **physical copy** (`StorageObject`). A `StorageObject` knows nothing about folders (ADR-0014).
- Multipart storage (deferred, LD-09): `StorageObject.layout` is reserved with value `WHOLE` in the MVP. A future `CHUNKED` layout adds a `chunk_manifest` and `chunks` table (ordering, per-chunk locator, per-chunk hash, retry state) and a reassembly step in the transfer engine. The design needs no change to `FileAsset`. ADR-0008 records the reserved points and the limits of this plan.
