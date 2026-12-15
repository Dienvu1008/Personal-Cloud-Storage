# ADR-0016: Reconciliation model and sync-readiness fields

Status: Proposed
Locked decisions touched: LD-10 (no cross-device sync), INV-18, INV-08, INV-11, spec §12, §16

## Context
The MVP reconciles one device's catalog with provider state. It must not claim cross-device sync. The domain must nevertheless carry stable IDs, revisions, tombstones and idempotency keys so that a later metadata transport does not require rewriting the model.

## Decision

### Reconciliation (single device, MVP)
1. **Initial indexing** per provider: paginated, resumable, memory-bounded, progress reported. The cursor is persisted in `sync_cursors` after each committed batch.
2. **Event intake**: provider events (new, edited, deleted) are written to `remote_events` with a dedupe key, then applied in order by the reconciler. Events are never applied directly from the provider callback.
3. **Periodic reconcile**: a scheduled range scan compares provider state with the catalog to catch missed updates (spec: the update stream alone does not guarantee synchronization). Frequency and cost are configurable.
4. **Outcomes** are a fixed set: no change, update metadata, mark `MISSING`, adopt orphan (user choice), or open a conflict. The reconciler never deletes assets or remote objects.
5. **Idempotent**: running the reconciler twice yields the same state.
6. **Provider errors** during reconcile do not modify the catalog (INV-12). A partial scan is marked partial and cannot mark objects `MISSING`.

### Conflict handling
Conflict kinds and safe default actions are in data-model §3.10. `METADATA_DIVERGENCE` is reserved for the future sync transport and is never produced in the MVP.

### Sync-readiness fields (carried now, used later)
| Field | Purpose |
|---|---|
| UUIDv7 ids | Globally unique, creatable offline |
| `revision` | Per-entity change counter |
| `updated_at` | Last-writer information |
| `deleted_at` or `status = PURGED` | Tombstones, never silent row removal |
| `idempotency_key` on transfer jobs and commands | Replay protection |
| `device_id` in the manifest header and in `audit_events` | Origin of changes |
| `generation` and `previous_manifest_id` in manifests | Ordering of snapshots |

### Explicit non-goals
- No merge of two catalogs. Manifest import is restore-into-empty only (ADR-0009).
- No conflict resolution between devices.
- No use of Telegram message history as a metadata store.
- No UI or text that implies that two devices stay in sync.

A future sync transport needs its own specification (authoritative store, trust model, conflict policy). INV-18 stays in force until it exists.

## Alternatives considered
- Build CRDT or operation-log sync now: out of scope and risks the MVP.
- Omit the fields until sync is designed: forces a migration over user data.

## Consequences
- Positive: cheap now, large saving later.
- Negative: a few unused columns, and discipline to maintain `revision` correctly (tested by a repository invariant).

## Validation
- Property: every mutation increments `revision` and updates `updated_at` exactly once.
- Reconciler idempotency test. Partial-scan test (no `MISSING` marking). Missed-update test with a fake provider that drops events.

## Open questions
- Reconcile frequency and its Telegram cost (S-04 measurement).
