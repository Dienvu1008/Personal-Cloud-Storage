# Local Disk Provider Design (M2)

Status: Final draft for M2. Implements C-4 (approved) and C-5 (approved with conditions). Code follows after the C-3 dependency list is approved.

**Metadata format.** `serde_json` was not approved for this crate (U-1), so sidecar and trash metadata files (`*.meta.pcs`, `meta.pcs`) use a versioned line format: the first line is `pcs-meta 1`, then one `key=value` per line in a fixed key order. Values are percent-escaped (`%`, newline, carriage return, `=` and non-printable bytes), so any path round-trips exactly. Unknown keys are rejected, which makes damage detectable. The parser is covered by round-trip and malformed-input tests.

**Writes (O-3).** The provider writes only inside a managed root, its `.pcs-tmp/` staging areas and the provider-managed `.pcs-trash/`. It never creates new files inside imported or user-managed folders, except that restore puts a trashed file back where it was.

## 1. Root kinds

| Kind | Purpose | Layout | M2 operations |
|---|---|---|---|
| **Managed root** | PCS-owned storage inside the app data directory (spec: internal application storage) | `objects/<first two hex chars of object id>/<object id>.obj`, sidecar `<object id>.meta.pcs`, `.pcs-tmp/`, `.pcs-trash/` | put, get, verify, list, find_by_marker, trash, restore, list_trash, purge |
| **User directory root** | A folder the user selected. Files stay where they are, with their physical names untouched | User files anywhere below the root. PCS writes only inside the reserved names in section 4 | scan and import (catalog references files in place), get (export a copy), verify, list, trash, restore, list_trash, purge |

**Not in M2:** writing new user-visible files into a user directory (`put` there returns `Unsupported`), resumable transfers, OS recycle bin, file-system change watching (`notify` is not requested).

## 2. Locator format v1 (opaque to the domain, INV-24)

`"LD" | version (1 byte = 1) | kind (1 byte) | payload`

| Kind | Payload |
|---|---|
| `0x01` managed object | 16-byte storage object id |
| `0x02` user file | UTF-8 relative path, `/` separated, exactly as stored on disk (not NFC-normalized) |

Validation (`validate_locator`, also applied before every file-system access, threat T-10): non-empty, no leading `/`, no drive letter or UNC prefix, no `..` or `.` component, no empty component, no NUL, no backslash, not inside a reserved name, at most 4096 bytes. The resolved path must stay under the canonical root.

Names that are not valid Unicode on disk cannot be represented and are **reported as skipped** during import. They are never renamed.

## 3. Write path and crash safety (managed root `put`)

1. Check `ctx.cancel`. Check free space where measurable (`InsufficientSpace` before writing).
2. Create `.pcs-tmp/<object id>.part` with create-new semantics (never overwrite).
3. Stream from the source in 1 MiB chunks. Update SHA-256 while writing. Check cancellation between chunks.
4. `sync_all` the temp file. Compare the size with the expected size.
5. Write the sidecar `<object id>.meta.pcs.part` (marker, size, payload hash, optional clear hints), `sync_all`, publish it as `<object id>.meta.pcs` with a **no-replace hard link** (section 5.2), then remove the `.part` name.
6. **Commit point:** publish `.part` as `objects/xx/<object id>.obj` with a no-replace hard link (same volume by construction), then remove the `.part` name. An object or sidecar another process created after the existence check is never replaced: the put fails with `Collision`, removes the sidecar it wrote, and leaves the other file unchanged (M3.0).
7. Return `Stored`.

A crash after the link and before the `.part` name is removed leaves a committed object and a `.part` leftover. Recovery removes the leftover and keeps the object.

Recovery scan on provider open: `.part` files are removed (PCS-owned temporary data). A sidecar without its object is removed. An object without a sidecar is reported as `orphan object` and kept. `find_by_marker` returns only objects whose final file and sidecar both exist and agree on size.

Directory fsync: performed on Unix-like systems. Windows has no directory fsync; durability of the rename relies on NTFS metadata journaling. Documented limitation.

## 4. Reserved namespace (C-5 condition 10)

| Name | Where | Owner | Rules |
|---|---|---|---|
| `.pcs-trash/` | top level of each root | PCS | Holds trashed objects. Never listed, scanned or imported as user files |
| `.pcs-tmp/` | top level of each root | PCS | Temporary files. Cleaned at open |
| `objects/` | managed root only | PCS | Object store |

- PCS creates each reserved directory with an ownership file `PCS-RESERVED.pcs` (line format, kind `reserved`, keys `name` and `root_id`) and a `README.txt` that says what the folder is, that it is not a backup, and how to purge.
- If a root already contains `.pcs-trash` or `.pcs-tmp` **without** a valid `PCS-RESERVED.pcs` (or as a file or link instead of a folder), opening the provider fails with `reserved name occupied by content PCS did not create`. Both names are checked before either is created, so a refused folder is left exactly as it was. PCS never writes into, renames or deletes user content to claim the name. A reserved name with trailing dots or spaces counts as the same name, because Windows strips them.
- Users who move or edit files inside `.pcs-trash/` by hand can break restore. The provider then reports those items as damaged (section 6) and never purges them automatically.
- Names are compared case-insensitively on case-insensitive file systems (Windows, default macOS).

## 5. Trash, restore and purge (C-5)

Logical deletion (trashing a `FileEntry` or a `FileAsset` in the catalog) is a catalog operation and **never** calls the provider (C-5 conditions 1 and 2; implemented as use cases in M3). The provider operations below are physical only.

### 5.1 Trash item layout

`.pcs-trash/<trash id>/` holds `meta.pcs` (the journal) and `payload`. `trash id` is `t` followed by a 128-bit operation id in hex. The id is the first 16 bytes of SHA-256 (approved `sha2`) over std's OS-seeded `RandomState` keys, a process-wide counter, the process id, the thread id and the time in nanoseconds. No new dependency. The id encodes neither the object, the path nor the time. The creation time is stored separately as `trashed_at`. A reference kept from an earlier trash of the same object therefore never names a later one. The slot is created with create-new semantics: an existing slot gives `Collision` and nothing moves, so even an id collision cannot overwrite anything.

**Root identity.** One provider instance owns exactly one root (`LocalDiskProvider::open` takes one path). Each root has a stable provider-owned `root_id` (128-bit, same generator), written into `PCS-ROOT.pcs` (managed roots) and into both reserved ownership files. Open refuses a root whose markers disagree (copied or merged folders) and a root inside another PCS root's tree (nested roots are not supported). Every trash journal records `root_id`. An item whose `root_id` differs from the root it sits in is listed as `DAMAGED` and is never changed by recovery.

`meta.pcs` (line format, kind `trash`): `trash_id`, `root_id`, `state` (`PREPARING`, `TRASHED`, `RESTORING`, `RESTORED`, `PURGING`, `DAMAGED`), `method` (`rename` or `copy`), `provider` (root kind), `object_kind`, `original_locator` (hex), `original_relative_path`, `size`, `payload_hash` (when known), `trashed_at`, `restore_target` (during a restore), and for managed objects the sidecar fields `marker` and `hint_*`, so restore can rebuild the sidecar. It contains **no** file content and no secrets. The provider does not know the catalog's provider id. `root_id` identifies the trash namespace and `provider` records the root kind. Every state change writes `meta.pcs.part` and renames it over `meta.pcs`.

### 5.2 Trash (journaled)

| Step | Same volume (preferred, condition 7) | Cross volume (condition 8) |
|---|---|---|
| 1 | Write `meta.pcs` with `state = PREPARING`, `sync_all` | same, `method = copy` |
| 2 | Atomic rename original → `payload` | Copy original → `payload.part` in 1 MiB chunks with SHA-256 |
| 3 | – | `sync_all`, compare size and hash with the original (re-read). On mismatch: delete `payload.part`, keep the original, error |
| 4 | – | Rename `payload.part` → `payload`, then remove the original |
| 5 | Update `meta.pcs` to `state = TRASHED` | same |

The journal is first written with `method = rename`. "Rename" now means a **no-replace move** (M2.6a): the destination is published as a hard link of the source, which the file system refuses atomically if the destination exists, and the source is removed afterwards. `std::fs::rename` is not used for moves, because it replaces an existing destination on Windows and Unix and so leaves a race between an existence check and the commit. If the link fails with "not same device" (`EXDEV`, `ERROR_NOT_SAME_DEVICE`, Rust `ErrorKind::CrossesDevices`), the journal is rewritten with `method = copy` and the copy method runs; its verified copy is also published with a no-replace link. If removing the source fails, the destination this move published is removed again. Any failure before the original is removed deletes the item directory and leaves the original untouched. For a managed object, the sidecar is removed after the payload moved (its fields are in the journal).

**Requirement:** the file system must support hard links (NTFS, ext4 and APFS do; FAT and exFAT do not). Where hard links are unavailable, trash and restore fail with `Permanent`, change nothing and never fall back to a replacing rename.

### 5.3 Restore (condition 3)

1. Read `meta.pcs`. If missing or unreadable: the item is `DAMAGED` (condition 6, section 6).
2. If the target is free: journal `RESTORING` with the target, rebuild the managed sidecar, rename `payload` back (across volumes: copy to `<target>.pcs-part` next to the target, verify, rename, then remove `payload`), journal `RESTORED` and remove the item directory. A failure before the payload moved removes the rebuilt sidecar and returns the journal to `TRASHED`.
3. If the original path is occupied: fail with `Collision`. Never overwrite. The caller may pass an explicit alternative relative path. This holds even if another process creates the target after the check: the commit step is the no-replace publication of section 5.2, so the other file stays unchanged, the rebuilt sidecar is removed, the journal returns to `TRASHED` and the item stays restorable under the same reference. The rebuilt sidecar is published the same way.
4. Recreate missing parent directories of the original path.
5. The catalog restore (entry, asset and storage object state) is the application's job (M3). The provider returns the restored locator.

### 5.4 Purge (condition 4)

- Requires `PurgeConfirmation { trash, confirmed: Confirmation }`. There is no purge-all without listing items. The journal is set to `PURGING` before files are removed.
- `DAMAGED` and orphan items require `Confirmation::ConfirmedIncludingLastCopy`, because PCS cannot prove another copy exists.
- The last-valid-copy check against the catalog (condition 5, INV-11) runs in the application before constructing the confirmation (M3).

### 5.5 Interrupted operations (condition 9)

| State found at open | Action |
|---|---|
| `PREPARING`, original still present, no payload | Remove the item directory (only PCS-written metadata). Original untouched |
| `PREPARING`, payload present, original absent (rename completed) | Mark `TRASHED` |
| `PREPARING`, copy method, `payload.part` present | Remove `payload.part`. Original untouched |
| `PREPARING`, copy method, `payload` and original both present | Compare hashes. Equal: remove original, mark `TRASHED`. Different: keep both, mark `DAMAGED`, report |
| `PREPARING`, payload and original both missing | Mark `DAMAGED`, report |
| `PREPARING` after a same-volume link, payload and original both present (crash before the source was removed) | Same as the copy-method row: equal hashes, so the original is removed and the item is marked `TRASHED` |
| `RESTORING`, payload present, target absent | Back to `TRASHED`. A rebuilt sidecar without its object is removed by the object scan |
| `RESTORING`, payload absent, target present | Remove the item directory (restore finished) |
| `RESTORING`, payload and target both present (copy method) | Compare hashes. Equal: remove the item directory. Different: keep both, mark `DAMAGED` |
| `RESTORED` item directory still present | Remove the directory if the target exists with the recorded size, otherwise mark `DAMAGED` |
| `PURGING` | Finish removing the item |
| Item directory with no journal and no payload | Remove it (only a crashed first journal write can leave this) |
| Payload without `meta.pcs`, or a stray file in `.pcs-trash/` | Orphan item: listed as `DAMAGED`, never purged automatically |

Trash recovery runs before the object scan of section 3.

### 5.6 Other failures

| Failure | Behavior |
|---|---|
| Disk full during copy | `InsufficientSpace`. Remove `payload.part`. Original untouched |
| Trash slot exists | `Collision`. Never overwrite |
| Original missing when trashing | `NotFound` |
| Permission denied | `Permanent` with the OS message. Nothing moved |

### 5.7 What PCS Trash is not
PCS Trash is on the same disk as the original. It is **not a backup and not data protection**: disk failure, loss of the device or deleting the folder outside PCS loses both. The UI and the `README.txt` say so.

## 6. Damaged and orphan items
A trash item whose metadata is missing, unreadable, or inconsistent with its payload is listed with state `DAMAGED` and its observed size. Restore requires an explicit target path. Purge requires the strongest confirmation.

## 7. Import from a user directory (catalog integration in M2)

**Scan (D-1).** The separate port `pcs_ports::DirectoryScan` (not part of `StorageProvider`) is implemented by user-directory roots only.
- The walk is depth-first, in byte order of the encoded names, with each directory before its contents. Paging uses an opaque cursor: the relative position of the last item.
- Memory is bounded by the page size plus the directories along the current path. The whole tree is never held.
- Each file comes with an opaque locator (kind `0x02`), its path components exactly as on disk (never normalized) and a `SourceFingerprint`: size, modification time in ns, and identity. Identity is device and inode on Unix. On Windows it is the creation time, which is extra metadata rather than true identity, because std has no stable file index there.
- Skipped items have a structured `SkipReason`: `PermissionDenied`, `UnsupportedPath`, `Link`, `NonUnicodeName`, `UnreadableDirectory`, `NestedRoot`, `NotAFile` or `Io`. Each has a relative display path only and a short detail (an error kind, never an OS message with an absolute path).
- Links, junctions and every Windows reparse point (`FILE_ATTRIBUTE_REPARSE_POINT`) are never followed. The top-level PCS folders are not returned.
- A subfolder that is itself a PCS root is reported as `NestedRoot` and never entered. Names that are not valid Unicode are reported, never replaced.

**Import (`pcs-application::import`, O-2).** A narrow use case over ports only:
1. Each file is hashed through `StorageProvider::verify(Hash)`, which streams in 1 MiB chunks, before any transaction. No provider call ever happens inside a transaction (I-10).
2. One transaction per file (I-9) writes everything for that file:
   - a `FileAsset` (`original_name` = the on-disk name, verbatim),
   - a `StorageObject` (`PRESENT`, `VERIFIED_HASH`, `encryption_mode = NONE`, payload hash = plaintext hash, marker `import:<object id>`),
   - its `source_fingerprints` row,
   - and either a `FileEntry` (NFC name) or a `NAME_COLLISION` conflict.
3. Directories become folders (NFC names). A folder whose logical key collides with a sibling folder claimed by another physical directory in the same run is not merged. A `NAME_COLLISION` conflict is opened and that directory's files are recorded without entries (`unplaced`).
4. **Idempotent (D-3):** a file is known when `find_object_by_locator(provider_id, locator)` finds it. `provider_id` is the configured provider instance. The unique index (provider_id, locator) is the guard: if a concurrent import inserted the row first, our insert fails with `Duplicate`, the whole file's transaction rolls back, and the existing row is reloaded and counted as `reconciled_duplicates`. A second mapping is never created.
5. **Name collisions (C-4, O-1):** names are unique among live folders and entries together in one folder (data-model.md 3.6), so a file collides with an existing folder of the same logical name just as with an entry, and a directory collides with an existing entry (M3.1 closed a gap here: M2.5 checked each kind separately). No entry is created. The asset and storage object are recorded and a `NAME_COLLISION` conflict is opened with the reason (`NFC`, `CASE`, `IDENTICAL`). It names the imported file's relative path and the existing entry (name, asset id, original name). The application cannot decode the existing object's locator (INV-24), so the existing side is identified by entry and asset rather than by physical path. Nothing is merged, renamed or overwritten.
6. **Rescan (D-4):**
   - `Fast` (default) compares the recorded fingerprint. If it is equal, the file is counted as `metadata_unchanged` and only `observed_at` (catalog freshness) is updated; content is NOT re-verified. If it differs, the file is re-hashed. A matching hash records `VERIFIED_HASH`. A different hash opens one `LOCAL_MODIFIED` conflict and changes no catalog field.
   - `Deep` re-hashes every known file. It records `VERIFIED_HASH` or `FAILED` with a new `verified_at`, and opens `LOCAL_MODIFIED` on a mismatch.
   - **Limitation:** a same-size change that preserves the modification time (and, on Windows, the creation time) escapes a fast rescan. Only a deep verification finds it. A test demonstrates this.
7. The report lists imported, unplaced, metadata-unchanged, content-verified, local-modified, name collisions, reconciled duplicates, skipped items and per-file issues (relative paths only). A failpoint after each file commit (`import.after_file_commit`) proves an interrupted import restarts without duplicates (I-8).

Source files are never modified, moved or opened for writing (I-12, tested with read-only files).
