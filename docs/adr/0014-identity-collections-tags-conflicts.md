# ADR-0014: Ownership, accounts, FileEntry, collections, tags and conflicts

Status: Proposed ADR with approved directions: AQ-03, AQ-04 (`FileEntry`), and in Step 3 **asset-level favorites, collections and tags**.
Locked decisions touched: P-04, INV-02, INV-03, INV-05, INV-11, spec §7, §10, §16, approved AQ-03/AQ-04
Full field lists: [data-model.md](../02-architecture/data-model.md)

## Context
Folders are logical and independent of physical storage. You want multiple catalog locations for one piece of content (logical references, favorites, multiple folder locations) without duplicating physical content, and a `StorageObject` that knows nothing about folders. Ownership of PCS data also needs to be separate from storage-provider accounts.

## Decision

### 1. Three separate concerns
| Concern | Entity | Meaning |
|---|---|---|
| Content identity | `FileAsset` | One logical piece of content: stable id, version, hashes, size, MIME type. **No folder, no display name.** |
| Catalog location | `FileEntry` | A named node in the virtual filesystem that references one `FileAsset`. Has a parent folder, a display name, a state. |
| Physical copy | `StorageObject` | One stored copy of one version of one `FileAsset`. Knows its asset and provider. **Knows nothing about folders or entries.** |

`FileEntry → FileAsset → StorageObject → StorageProvider`. Folder membership exists only on `FileEntry`.

### 2. FileEntry rules
- Many entries can reference one asset. Each has its own parent folder, display name, trash state, and creation time.
- `entry_kind`: `PRIMARY` (the entry created when the asset was imported) or `REFERENCE` (created by a "create logical reference" action). The two behave the same in listings. The kind is informational and drives wording and delete confirmations.
- Unique sibling name: (`parent_folder_id`, `name_normalized`) among live entries (entries and sub-folders share one namespace under a folder, enforced across both tables by the domain).
- **Rename and move change only `FileEntry`** (INV-04, INV-05). No `StorageObject` or `TransferJob` is touched.
- **Logical reference** (copy kind 1): creates a new `FileEntry` for the same asset. No new content, no transfer.
- **Physical content copy** (copy kind 2): creates a new `FileAsset`, new `StorageObject`s and a new `FileEntry`, using download and upload, or a provider-side copy if the provider declares that capability. The two copy kinds are different use cases and are never inferred from each other.
- **Favorites, collections and tags are asset-level (approved).** Favorites are a system collection (`system_key = 'favorites'`) whose items reference `FileAsset`. Collections and tags reference `FileAsset` many-to-many. **Every `FileEntry` of one asset shares these properties.** Favoriting a file from any of its locations marks the asset, so all its entries show as favorites. Tagging likewise applies to the asset.
- **Extensibility, not implemented in the MVP:** optional entry-level metadata (entry tags, entry favorites) can be added later as **additive** tables keyed by `entry_id` (for example `entry_tags`, `entry_collection_items`), with the asset-level tables unchanged. The MVP defines no such tables, no code and no UI. A future query that shows "properties of this entry" would union asset-level and entry-level sets. The manifest schema can add new record types in a minor version for them (ADR-0009 versioning rules).

### 3. Lifecycle and deletion (explicit scopes, INV-10)
| Scope | Action | Effect on `StorageObject` |
|---|---|---|
| `REMOVE_ENTRY` | Trash or delete one `FileEntry` | None. If other live entries remain, the asset stays active. If it was the last live entry, the asset becomes `TRASHED`. |
| `REMOVE_ASSET_FROM_CATALOG` | Trash every entry of the asset and the asset | None. Physical copies remain and are listed as "unreferenced" in the provider view, never silently removed. |
| `REMOVE_STORAGE_OBJECT` | Delete one physical copy at one provider | Deletes that copy. Refused if it is the last valid copy unless confirmed (INV-11). |
| `REMOVE_ALL_REPLICAS` | Delete every physical copy | Same last-copy rule, with an explicit extra confirmation. |

Every deletion first produces a `DeletePlan` listing affected entries, assets and storage objects. The UI shows it. Execution requires the matching confirmation (INV-19). A trashed entry can be restored until it is purged. Purging the last entry of an asset follows the scope chosen at that time and never implies a storage deletion unless the scope says so.

### 4. Owner and Account lifecycle (AQ-03)
| Entity | Meaning | Lifecycle |
|---|---|---|
| `Owner` | The local PCS profile that owns catalog data. One in the MVP. | Created at first launch. Never deleted automatically. Deleting it deletes catalog data only after a typed confirmation, and never touches provider data. |
| `Account` | An identity at a provider (for Telegram, a Telegram user). Holds `external_ref` and `secret_ref`, no secrets. | `ACTIVE` after authorization, `AUTH_REQUIRED` when the session expires, `DISABLED` by the user, `REMOVED` after logout. |
| `StorageProvider` | A configured storage location under an account. | `CONNECTED` and the other connection states in the data model. |

Rules:
- Ownership of catalog data (`Owner → FileAsset`, `Folder`, `FileEntry`, `Collection`, `Tag`) does not depend on any account.
- **Removing an account** (logout) disables its providers. Storage objects at those providers become `UNKNOWN` (not `DELETED`). Assets, entries and cached content stay. The user is told which assets have no other valid copy.
- Re-adding the same account (same `external_ref`) re-attaches its provider and triggers reconciliation. Objects return to `PRESENT` or `MISSING` after reconcile.
- Local Disk uses a built-in account kind `LOCAL_DISK` with `external_ref = device-local id`.
- Credentials and sessions live only in the OS secure store and the TDLib directory. Removing an account deletes those and does not touch the catalog.
- Every `StorageProvider` and `StorageObject` has an identifiable owner through its asset and account (P-04).

### 5. Conflicts
Stored in a `conflicts` table (kinds and safe default actions in the data model). Automatic resolution is limited to non-destructive status updates. Anything that removes data requires a `DeletePlan`, the last-copy check and confirmation.

### 6. Manifest impact
The manifest carries `entry` records instead of `alias` records (ADR-0009). Storage objects reference assets only.

## Alternatives considered
| Option | Verdict |
|---|---|
| `folder_id` directly on `FileAsset` (the spec's implied model, my earlier proposal) | Rejected by you. Cannot represent multiple locations. |
| `FileAsset` plus a separate `AssetAlias` table (my earlier proposal) | Replaced by `FileEntry`. Two kinds of item in every listing, and the primary placement lives on a different entity than the alias. |
| One `FileEntry` row per location, with `FileAsset` as content identity only | Chosen. Uniform listings, uniform rename and move. |
| Storing tags and collections on entries | Considered, see Open questions. |
| A `StorageObject` per entry | Rejected. Physical copies belong to content. |

## Consequences
- Positive: the domain separates content, location and storage cleanly. Folder operations never touch content. A single query path lists a folder. Logical references need no special case.
- Negative: one more join (entry to asset) on every listing. Names live on entries, so `FileAsset` has no display name. The provider-visible filename in unencrypted mode comes from `FileAsset.original_name` captured at import (informational), not from any entry.
- Risk: entries and sub-folders share a namespace. Enforce the uniqueness in the domain and verify it in the integrity scan.

## Validation
- Property tests over random sequences of create, rename, move, reference, trash, restore, purge: the set of `StorageObject`s is unchanged by every operation except explicit storage-scope deletions (INV-04, INV-05).
- Delete planner tests for each scope, including the last-copy case.
- Listing benchmark at 100K entries with joins (Phase 04, S-05b data).
- Manifest round trip includes entries.

## Resolved
- Favorites, collections and tags attach to **assets** (your Step 3 decision).

## Open questions
1. Should logical references be visible in search results by default? Proposed: yes, marked as references.
2. Should a trashed entry still appear in its asset's "locations" list? Proposed: yes, as trashed.
