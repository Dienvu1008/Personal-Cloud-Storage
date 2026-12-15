# Invariants

INV-01..20 are **locked** (spec §20). INV-21..33 are **proposed** and become locked on approval. Each invariant has an enforcement mechanism. "CI" means a check that fails the build.

## Locked invariants

| ID | Invariant | Enforcement | Test type |
|---|---|---|---|
| INV-01 | Domain code cannot import Telegram or TDLib modules. | A `cargo metadata` test asserts `pcs-domain`, `pcs-ports` and `pcs-application` have no path to any `tdjson` or Telegram crate. `cargo-deny` bans list. A text scan for `tdlib` or `telegram` in those crates. | CI, unit |
| INV-02 | Every logical file has a stable asset ID. | `asset_id` is a UUID primary key and is immutable (trigger plus repository API has no setter). | Unit, property |
| INV-03 | Every physical storage copy has a unique storage object ID. | UUID primary key. A storage object is created before any provider call (write-ahead intent). | Unit |
| INV-04 | A logical rename must not require content re-upload. | Rename use case has no provider port dependency. Dependency-injection test: the use case compiles with a provider that panics on any call. | Unit |
| INV-05 | A logical move must not silently delete physical content. | Same as INV-04. Property test over random folder trees: storage objects before and after are equal. | Property |
| INV-06 | Cache eviction must not delete authoritative content. | The cache manager's filesystem scope is the cache root only. A `CacheEntry` cannot reference a Local Disk provider path. A test with the provider root as the cache target is rejected. | Unit, integration |
| INV-07 | A failed upload must not mark a remote object as verified. | `verification_status` can reach `VERIFIED_*` only through the `verify` transition, guarded by the state machine. | Unit, fault injection |
| INV-08 | A transfer must be idempotent or safely reconcilable. | Idempotency key, unique partial index on active jobs, write-ahead intent, marker reconcile. ADR-0011. | Fault injection |
| INV-09 | An incomplete download must never be exposed as a complete file. | Temp name in the same directory, fsync, atomic rename. The cache index row is created after the rename. | Fault injection |
| INV-10 | A deletion operation must explicitly identify its target scope. | `DeleteScope` is a required enum with no default. A `DeletePlan` is produced and shown before execution. | Unit, compile-time |
| INV-11 | The system must not silently delete the last known valid copy. | The delete planner counts valid copies. A plan that removes the last one requires an explicit `ConfirmLastCopy` token. | Property |
| INV-12 | Provider errors must not corrupt the logical filesystem. | Provider calls run outside DB transactions. Results are applied in one short transaction. | Fault injection |
| INV-13 | Database migrations must preserve existing user data. | Golden databases per schema version migrated forward. Row-count and hash checks. A backup is taken before migration. | Integration |
| INV-14 | Credentials must never be written to ordinary application logs. | Secret types implement `Debug` as `[REDACTED]`. A log-capture test runs flows with canary secrets. Gitleaks in CI. | Unit, CI |
| INV-15 | Local catalog recovery must be independently testable. | A recovery test harness restores from a manifest into an empty database on a fresh directory. | Integration |
| INV-16 | Provider capabilities must be explicit. | `ProviderCapabilities` has no default values. Unsupported operations return `Unsupported` and are covered by a contract test suite. | Contract |
| INV-17 | UI must not become the authority for transfer state. | The transfer state lives in the Rust core and its database. The core runs with no Dart isolate in an integration test. | Integration |
| INV-18 | Cross-device synchronization must not be assumed without an implemented metadata transport. | No sync code or UI in the MVP. Documentation scan. | Review |
| INV-19 | All destructive operations must have explicit confirmation or a defined safe policy. | Destructive use cases take a `Confirmation` argument. The FRB API rejects calls without it. | Unit |
| INV-20 | Encryption keys must not be stored alongside encrypted file content without independent protection. | A wrapped key bundle uploaded remotely contains only the recovery-key slot. A test asserts that no unwrapped key material and no passphrase slot is uploaded by default. | Unit |

## Proposed invariants (pending approval; INV-21 to INV-24 relate to approved AQ-01 and AQ-02, INV-26 to AQ-09, INV-31 to AQ-04, INV-32 to AQ-06 and your requirement on reconciliation)

| ID | Invariant | Enforcement | Test type |
|---|---|---|---|
| INV-21 | `plaintext_hash` always refers to the original bytes and `payload_hash` to the bytes stored at the provider. For unencrypted objects the two are equal and `encryption_mode = NONE`. | Constraint check in repository. | Unit |
| INV-22 | A storage object is `VERIFIED_HASH` only after a payload round-trip was hashed, or the provider returned a trusted content hash. A matching size alone yields `VERIFIED_SIZE`. | State machine. | Unit |
| INV-23 | Every provider call that creates remote state is preceded by a durable intent record. | Port wrapper writes the intent first. Failpoint tests kill the process between steps. | Fault injection |
| INV-24 | The domain stores provider locators as opaque, versioned blobs. Only the owning adapter parses them. | Type system: `ProviderLocator(Vec<u8>)` with no accessors in the domain. | Compile-time |
| INV-25 | A recovery manifest contains no secrets, sessions or API credentials. | A denylist schema test, plus a canary test. | Unit |
| INV-26 | No encrypted upload is created unless `recovery_state = CONFIRMED`. Encryption is never enabled implicitly or retroactively. | Use-case guard. State machine test. | Unit |
| INV-27 | A file larger than the provider's current limit is rejected before any bytes are transferred. | Pre-flight check in the transfer engine. | Unit |
| INV-28 | The Rust core can run, and transfers can continue, with no Flutter engine attached. | Headless integration test. | Integration |
| INV-29 | Telegram-specific code is compiled only into `pcs-infra-telegram`. The provider is behind a Cargo feature and a runtime gate (`compliance_approved`). | CI build matrix with and without the feature. | CI |
| INV-30 | Database writes happen only through the repository layer, in a single-writer context. | The connection type is private to `pcs-infra-sqlite`. | Compile-time |
| INV-31 | A `StorageObject` has no reference to a folder or `FileEntry`. Folder operations never touch storage objects. | Schema has no such column. Property test over random folder operations. | Property |
| INV-32 | An upload whose remote outcome is `IN_FLIGHT` cannot be retried, restarted or marked permanently failed until reconciliation is `DONE`. | Guards G-1, G-4 in the transfer state machine. | Unit, model-based, fault injection |
| INV-33 | Decrypted plaintext exists on disk only in registered temporary files in the app-private temp directory, or in a user-requested export. Temp plaintext is removed after use and at startup. | `temp_files` registry. Canary-string scan of the data directory. | Fault injection |

## Coverage matrix (target by phase)

| Phase | Invariants verified at exit |
|---|---|
| 01 | INV-01, 02, 03, 10, 13, 14, 16, 24, 30, 31 |
| 02 | INV-04, 05, 09, 12, 21 |
| 03 | INV-07, 08, 17, 22, 23, 27, 29, 32 |
| 04 | INV-04, 05, 11, 19 |
| 05 | INV-17, 19 |
| 06 | INV-06, 09, 33 |
| 07 | INV-15, 20, 25, 26 (state machine tested from Phase 01) |
| 08 | All, re-run as regression |
