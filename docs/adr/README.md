# Architecture Decision Records

All ADRs below are **Proposed**. Some record approved directions from your Step 2 review (see the decision register for approved, proposed and deferred items). A status moves to Accepted only when you approve the ADR itself. Locked decisions (see the [decision register](../00-governance/decision-register.md)) are referenced, not re-decided.

| ADR | Title | Status | Needs spike |
|---|---|---|---|
| [0001](0001-record-architecture-decisions.md) | Record architecture decisions and decision states | Proposed | – |
| [0002](0002-rust-workspace-and-dependency-rule.md) | Rust workspace layout and machine-checked dependency rule | Proposed | – |
| [0003](0003-flutter-rust-bridge-boundary.md) | Flutter–Rust bridge and a core that outlives the UI | Proposed | S-02, S-06 |
| [0004](0004-tdlib-integration-and-native-build.md) | TDLib integration through the JSON interface and per-platform native builds | Proposed | S-03, S-04 |
| [0005](0005-sqlite-access-layer-and-migrations.md) | SQLite access layer: **rusqlite is the Phase 01 baseline** | **Accepted** (with conditions) | – |
| [0006](0006-sqlite-at-rest-protection.md) | SQLite at-rest protection: comparison (not locked) | Proposed | S-05b |
| [0007](0007-hash-model.md) | Hash model: `plaintext_hash` and `payload_hash` | Proposed | – |
| [0008](0008-large-file-policy.md) | Large-file policy: reject over limit, no chunking in MVP | Proposed | S-04 |
| [0009](0009-recovery-manifest.md) | Versioned recovery manifest | Proposed | Phase 07 prototype |
| [0010](0010-key-management-and-recovery.md) | Key architecture: recovery KEK, random DEKs, discoverable key metadata (KEK model approved in direction) | Proposed, implemented in Phase 01 | tests K-1..K-10 |
| [0011](0011-transfer-state-machine-and-background-execution.md) | Transfer state model (separate dimensions), mobile background execution, reconcile-before-retry | Proposed (AQ-06 direction approved) | S-04, S-06, iOS device tests |
| [0012](0012-telegram-compliance-gate.md) | Telegram compliance gate procedure | Proposed | S-07 |
| [0013](0013-telegram-storage-layout-and-remote-mapping.md) | Telegram storage layout and remote mapping | Proposed | S-04 |
| [0014](0014-identity-collections-tags-conflicts.md) | Owner/Account, FileAsset/FileEntry/StorageObject, Collection, Tag, Conflict | Proposed (AQ-03, AQ-04 direction approved) | – |
| [0015](0015-platform-priority-and-ci.md) | Platform priority and CI strategy | Proposed | – |
| [0016](0016-reconciliation-and-sync-readiness.md) | Reconciliation model and sync-readiness fields | Proposed | S-04 |
| [0018](0018-phase-01-implementation-conventions.md) | Phase 01 implementation conventions and items needing confirmation | Proposed | – |
| [0017](0017-local-preview-and-temporary-file-handling.md) | Local preview generation and temporary-file handling | Proposed (AQ-10 direction approved) | Phase 06 |

## Template

```markdown
# ADR-NNNN: Title
Status: Proposed | Accepted | Rejected | Superseded by ADR-XXXX
Locked decisions touched: LD-xx (or none)
## Context
## Decision
## Alternatives considered
## Consequences (positive, negative, risks)
## Validation (spikes, tests, exit criteria)
## Open questions
```

A change to an Accepted ADR needs a new ADR that supersedes it.
