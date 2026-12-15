# ADR-0014: Owner/Account, Collection, Tag, Conflict, placement and aliases

Status: Proposed (AQ-03, AQ-04)
Locked decisions touched: P-04, INV-02, INV-03, INV-05, INV-11, spec §7, §10, §16

## Context
You asked for complete fields and relationships for Account, Collection, Tag and Conflict state, with collections and tags many-to-many with `FileAsset`. The review found related gaps: `owner_id` is undefined, `FileAsset` has no folder field, and the "logical reference" copy has no representation.

## Decision
Full field lists are in [data-model.md](../02-architecture/data-model.md). Summary of the decisions:

1. **Owner and Account are separate.** `Owner` is the local profile. `Account` is an identity at a provider and holds no credentials, only `secret_ref`. One Owner has many Accounts. A StorageProvider belongs to an Account.
2. **Collections** are manual lists of references (`collection_items`, many-to-many, tombstoned). **Favorites** is a system collection (`system_key = 'favorites'`) that cannot be renamed or deleted. Smart collections are reserved (`kind = SMART`) and not built.
3. **Tags** are per-owner labels with a normalized unique name. `file_tags` is many-to-many with tombstones.
4. **Placement**: `FileAsset.folder_id` holds the primary placement. A file lives in exactly one folder. Rename and move change only metadata (INV-04, INV-05).
5. **Logical reference copy** is an `AssetAlias(alias_id, asset_id, folder_id, name)`. It shares content and all storage objects. Deleting an alias never affects the asset. Deleting an asset lists its aliases and requires confirmation.
6. **Physical content copy** creates a new `FileAsset` and new `StorageObject`s. The copy is performed by a download-and-upload, or by a provider-side copy if the provider declares that capability. The new asset has its own identity and version history.
7. **Conflicts** are stored in a `conflicts` table with `kind`, `state`, `resolution` and structured, non-secret details. Automatic resolution is limited to non-destructive state updates. Anything that removes data requires a `DeletePlan`, the last-copy check (INV-11) and a confirmation (INV-19).
8. **Trash**: `deleted_at` on `FileAsset` and `AssetAlias` moves them to the trash. Restore clears it. Purge is a separate confirmed operation that leaves a tombstone row (`status = PURGED`) so that manifests and future sync can represent deletion.

## Alternatives considered
- One-to-many placement table for every asset (hardlink model): flexible but complicates rename semantics (which name is authoritative) and listing queries. Aliases cover the stated need with less complexity.
- Copy as "new asset sharing storage objects": breaks INV-03 (one asset per storage object) and makes deletion semantics unclear.
- Store tags as a JSON column: loses many-to-many queries and indexing.
- A single `Account` entity for both owner and provider identity: confuses authorization with ownership, and the local owner has no provider.

## Consequences
- Positive: operations map one-to-one to the spec's required semantics. Many-to-many relations are indexable. Conflicts are queryable and testable.
- Negative: aliases add a second kind of item in folder listings. The listing query unions assets and aliases (benchmarked in Phase 04).

## Validation
- Property tests for the folder tree with aliases (no cycles, unique sibling names across assets and aliases).
- Delete planner tests: alias delete, asset delete with aliases, last copy.
- Manifest round trip includes aliases, tags and collections.

## Open questions
- Whether sibling name uniqueness applies across files and aliases together (proposed: yes).
- Whether aliases are visible in search results by default (proposed: yes, marked as links).
