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
5. Write the sidecar `<object id>.meta.pcs.part` (marker, size, payload hash, optional clear hints), `sync_all`, rename into place.
6. **Commit point:** rename `.part` to `objects/xx/<object id>.obj` (same volume by construction).
7. Return `Stored`.

Recovery scan on provider open: `.part` files are removed (PCS-owned temporary data). A sidecar without its object is removed. An object without a sidecar is reported as `orphan object` and kept. `find_by_marker` returns only objects whose final file and sidecar both exist and agree on size.

Directory fsync: performed on Unix-like systems. Windows has no directory fsync; durability of the rename relies on NTFS metadata journaling. Documented limitation.

## 4. Reserved namespace (C-5 condition 10)

| Name | Where | Owner | Rules |
|---|---|---|---|
| `.pcs-trash/` | top level of each root | PCS | Holds trashed objects. Never listed, scanned or imported as user files |
| `.pcs-tmp/` | top level of each root | PCS | Temporary files. Cleaned at open |
| `objects/` | managed root only | PCS | Object store |

- PCS creates each reserved directory with an ownership file `PCS-RESERVED.json` (provider id, format version, creation time) and a `README.txt` that says what the folder is, that it is not a backup, and how to purge.
- If a user directory already contains `.pcs-trash` or `.pcs-tmp` **without** a valid `PCS-RESERVED.json` for this provider, the provider refuses to write there, sets its status to `ERROR`, and reports `reserved name occupied by user content`. It never writes into, renames or deletes user content to claim the name.
- Users who move or edit files inside `.pcs-trash/` by hand can break restore. The provider then reports those items as damaged (section 6) and never purges them automatically.
- Names are compared case-insensitively on case-insensitive file systems (Windows, default macOS).

## 5. Trash, restore and purge (C-5)

Logical deletion (trashing a `FileEntry` or a `FileAsset` in the catalog) is a catalog operation and **never** calls the provider (C-5 conditions 1 and 2; implemented as use cases in M3). The provider operations below are physical only.

### 5.1 Trash item layout

`.pcs-trash/<trash id>/` holds `meta.pcs` and `payload`. `trash id` is `<storage object id>-<sequence>`, where the sequence increases per trash operation on that object. Repeated trash and restore cycles therefore never collide, and no randomness is needed.

`meta.pcs` (format version 1): `trash_id`, `state`, `original_locator`, `original_relative_path`, `object_kind`, `size`, `payload_hash` (when known), `trashed_at`, `method` (`rename` or `copy`), `provider_id`. It contains **no** file content and no secrets.

### 5.2 Trash (journaled)

| Step | Same volume (preferred, condition 7) | Cross volume (condition 8) |
|---|---|---|
| 1 | Write `meta.pcs` with `state = PREPARING`, `sync_all` | same, `method = copy` |
| 2 | Atomic rename original → `payload` | Copy original → `payload.part` in 1 MiB chunks with SHA-256 |
| 3 | – | `sync_all`, compare size and hash with the original (re-read). On mismatch: delete `payload.part`, keep the original, error |
| 4 | – | Rename `payload.part` → `payload`, then remove the original |
| 5 | Update `meta.pcs` to `state = TRASHED` | same |

A rename that fails with "not same device" (`EXDEV`, `ERROR_NOT_SAME_DEVICE`) switches to the copy method. This happens when the user directory contains mount points or junctions.

### 5.3 Restore (condition 3)

1. Read `meta.pcs`. If missing or unreadable: the item is `DAMAGED` (condition 6, section 6).
2. If the original path is free: rename `payload` back (copy-verify-remove across volumes), then mark `meta.pcs` `RESTORED` and remove the item directory.
3. If the original path is occupied: fail with `Collision`. Never overwrite. The caller may pass an explicit alternative relative path.
4. Recreate missing parent directories of the original path.
5. The catalog restore (entry, asset and storage object state) is the application's job (M3). The provider returns the restored locator.

### 5.4 Purge (condition 4)

- Requires `PurgeConfirmation { trash_ref, confirmed_by: Confirmation }`. There is no purge-all without listing items.
- `DAMAGED` and orphan items require `Confirmation::ConfirmedIncludingLastCopy`, because PCS cannot prove another copy exists.
- The last-valid-copy check against the catalog (condition 5, INV-11) runs in the application before constructing the confirmation (M3).

### 5.5 Interrupted operations (condition 9)

| State found at open | Action |
|---|---|
| `PREPARING`, original still present, no payload | Remove the item directory (only PCS-written metadata). Original untouched |
| `PREPARING`, payload present, original absent (rename completed) | Mark `TRASHED` |
| `PREPARING`, copy method, `payload.part` present | Remove `payload.part`. Original untouched |
| `PREPARING`, copy method, `payload` and original both present | Compare hashes. Equal: remove original, mark `TRASHED`. Different: keep both, mark `DAMAGED`, report |
| `RESTORED` item directory still present | Remove the directory if the original exists at the recorded path with the recorded size |
| Payload without `meta.pcs` | Orphan item: listed, never purged automatically |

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

1. Walk the root breadth-first, **not following** symbolic links, junctions or reparse points (reported as skipped). Skip reserved names.
2. For each regular file: stream SHA-256, create `FileAsset` (`original_name` = the on-disk name as read), a `StorageObject` (locator kind `0x02`, state `PRESENT`, `VERIFIED_HASH` because the bytes were just hashed), and a `FileEntry` whose name is NFC of the on-disk name.
3. Directories become catalog folders, with NFC names.
4. **Idempotent:** a file whose locator is already in the catalog for this provider is not imported again. A changed size or hash opens a `LOCAL_MODIFIED` conflict and changes nothing else.
5. **Name collisions (C-4):** if the NFC name (or the case key) of a file equals an existing live sibling, no entry is created. The asset and storage object are recorded (so the file is tracked and never lost from view) and a `NAME_COLLISION` conflict names both physical paths. Nothing is merged, renamed or overwritten.
6. The import produces a report: imported, already known, collisions, skipped (non-Unicode name, link, permission, reserved), errors.

The import use case lives in a new, narrow module `pcs-application::import`. The rest of `pcs-application` stays M3 scope.
