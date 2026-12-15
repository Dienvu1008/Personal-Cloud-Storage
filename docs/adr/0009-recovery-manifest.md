# ADR-0009: Versioned recovery manifest

Status: Proposed. AQ-08 approved: a minimal, versioned export moves to Phase 04. It must be independently testable and must not depend on Telegram being available.
Locked decisions touched: P-07, INV-15, INV-25 (proposed), spec §5 (Metadata recovery), §14

## Context
The spec requires a versioned recovery manifest that preserves file identity and remote object mapping. Local catalog data cannot be rebuilt from Telegram messages alone (spec §9). The manifest must be portable between platforms and installations, safe to import, and independent of Telegram.

## Decision

### Container
A single file, `<name>.pcsm`.

```text
Offset  Content
0       magic "PCSM"
4       container_version  u16  (1)
6       flags              u16  (bit0 = encrypted, bit1 = zstd)
8       header_length      u32
12      header (UTF-8 JSON, plaintext, small, no user data)
        { "format":"pcs-manifest", "container_version":1, "schema_version":"1.0",
          "manifest_id":"<uuid>", "created_at":"<RFC3339>", "encryption":{"mode":"PCS_ENVELOPE_V1"|"NONE","key_id":"<uuid>"} }
...     body: JSON Lines, zstd-compressed, then split into AEAD segments if encrypted
```

Encrypted manifests use the same segmented AES-256-GCM scheme as file payloads (security-model §5), keyed by a **manifest key** derived from the master key with HKDF (`info = "pcs-manifest-v1"`). A plaintext manifest requires an explicit user action and shows a warning.

### Records (JSON Lines, one object per line, in this order)
`header`, `owner`, `account`, `provider`, `folder`, `asset`, `entry`, `storage_object`, `collection`, `collection_item`, `tag`, `file_tag`, `conflict` (open only), `key_bundle_meta`, `tombstone`, `footer`.

`header` record fields: `schema_version`, `manifest_id`, `generation` (monotonic per catalog), `previous_manifest_id`, `created_at`, `created_by_device_id`, `app_version`, `core_schema_version`, `entity_counts`.

`footer` record: `entity_counts` again, and `body_sha256` over the canonical bytes of all preceding records.

Example `asset` record:

```json
{"t":"asset","asset_id":"0190f2a4-...","owner_id":"...","original_name":"Contract.docx",
 "mime":"application/vnd.openxmlformats-officedocument.wordprocessingml.document",
 "size":183422,"plaintext_hash":"9f86d0...","hash_algo":"SHA256","version":3,"revision":7,
 "created_at":"2026-01-02T10:00:00Z","updated_at":"2026-02-03T08:30:00Z","status":"ACTIVE"}
```

Example `entry` record (catalog location, name and folder live here):

```json
{"t":"entry","entry_id":"...","asset_id":"0190f2a4-...","parent_folder_id":"...","name":"Contract.docx","entry_kind":"PRIMARY","status":"ACTIVE","revision":2}
```

Example `storage_object` record (no folder, no entry):

```json
{"t":"storage_object","storage_object_id":"...","asset_id":"...","asset_version":3,"provider_id":"...",
 "provider_type":"TELEGRAM","locator_version":1,"locator":"<base64 opaque>","layout":"WHOLE",
 "size":183450,"plaintext_hash":"9f86d0...","payload_hash":"ab12...","encryption_mode":"PCS_ENVELOPE_V1",
 "key_id":"...","state":"PRESENT","verification_status":"VERIFIED_SIZE","created_at":"..."}
```

The manifest includes **provider references** (opaque locators plus provider type), **file metadata**, **both hashes**, **encryption metadata** (mode, `key_id`, envelope version) and **identity** (all ids, versions, revisions, tombstones). It never includes keys, sessions, API credentials, passphrases or key material (INV-25). `key_bundle_meta` carries slot types and KDF parameters only. The wrapped key bundle is a separate artifact (ADR-0010).

### Versioning rules
- `schema_version` is `major.minor`.
- A reader accepts the same major and any minor. Unknown fields are ignored and not preserved. Unknown record types within the same major are skipped with a warning count.
- A higher major is refused with a clear message naming the minimum app version.
- Changes that remove or reinterpret a field need a major bump. Additions need a minor bump.
- Every release that changes the catalog schema states whether the manifest schema changed. A test exports and re-imports with the previous and current app versions.

### Validation rules (importer)
1. Container magic, version, flags valid. Header size limit (64 KiB).
2. If encrypted: AEAD authentication succeeds for every segment, and the final segment flag is present (truncation detection).
3. Decompressed size and record count are below configured caps (to stop decompression bombs). Caps scale with the declared `entity_counts` but have an absolute maximum.
4. Footer counts equal header counts and actual counts. `body_sha256` matches.
5. IDs are valid UUIDs, unique within their type.
6. Referential integrity: every `folder.parent_folder_id`, `entry.folder_id`, `entry.asset_id`, `storage_object.asset_id`, `collection_item.*`, `file_tag.*` and `provider_id` resolves. The folder graph has no cycles and a single root per owner.
7. Hashes are 64 lowercase hex characters (SHA-256). Sizes are non-negative integers. Timestamps are valid RFC 3339 UTC.
8. Names are valid Unicode, have no path separators or control characters, and are NFC normalized (or are normalized on import with a warning).
9. Enum values are known (unknown values are errors for state fields, warnings for informational fields).
10. `locator` is validated by the owning provider adapter's `validate_locator`. An adapter that is not installed leaves the object `UNKNOWN` with the locator preserved.
11. No field name matches the secret denylist (`password`, `secret`, `token`, `api_hash`, `session`, `private_key`).

### Export behavior
- Runs in one read transaction for a consistent snapshot, streams to a temp file, calls fsync, then renames atomically. It never holds the whole catalog in memory (500K assets stays bounded).
- Triggered manually, and automatically after a threshold of changes or on a schedule and on clean exit. Keep a rolling set of local generations (default 5) in a user-visible backup folder.
- **Remote copy** is optional and needs the user's consent: upload the encrypted manifest to the provider as a normal object with a recognizable marker, so that it can be found by the salvage path. Never the plaintext manifest.
- Size estimate [estimate, to measure]: about 200 to 500 bytes of JSON per asset before compression. 500K assets is on the order of 100 to 250 MB raw, and compresses well.

### Import behavior (MVP)
1. **Verify only** (dry run): validate and print a report (counts, warnings, newest `updated_at`, what would be restored).
2. **Restore into an empty installation**: build a new database file in a temp location, apply all records in one transaction, run `integrity_check` and `foreign_key_check`, then atomically replace the target. The existing database, if any, is kept as a backup.
3. After import: all storage objects have `state = UNKNOWN` and `verification_status = UNVERIFIED`. A reconcile job queries each provider and promotes objects to `PRESENT` or `MISSING`, opening conflicts for mismatches. Import never claims remote availability on its own.
4. **Merge into an existing catalog is not supported in the MVP.** It is a sync problem (LD-10, INV-18).

### Recovery after local database loss

| Situation | Outcome |
|---|---|
| Manifest available, recovery key available | Full restore of structure, tags, collections, identities and mappings. Objects reconcile. |
| Manifest available, no key (encrypted manifest) | Manifest unreadable. Fall back to the next line. Stated plainly to the user. |
| Manifest lost, provider data intact, encrypted files, key available | Salvage: scan the provider for objects carrying PCS markers, rebuild assets under a "Recovered" folder with names from decrypted headers if stored there. Folders, tags and collections are lost. |
| Manifest lost, unencrypted files with PCS markers | Salvage as above, names from filenames. |
| Manifest lost, encrypted files, key lost | **Unrecoverable.** The UI says so explicitly. |
| Objects without markers (foreign files in the channel) | Offered as "foreign" assets for import, never adopted automatically. |

Data lost since the last export is lost for metadata (the manifest is a snapshot). The documentation states the recovery point objective in terms of the export schedule.

## Phase 04 minimal scope (AQ-08)
Phase 04 delivers only:
1. Local, plaintext-or-encrypted export and a **verify-only** import (dry-run report). Encrypted export needs the key bundle, which exists only after Phase 07, so Phase 04 ships **plaintext export with an explicit warning**, plus the container and header fields that Phase 07 will use for encryption.
2. Restore-into-empty-installation, tested against a Local Disk provider and fakes.
3. No remote copy, no Telegram code, no key bundle, no scheduled rolling backups. These arrive in Phase 07.

**Independence rule**: the export, validation and restore code lives in `pcs-application::recovery` and `pcs-infra-fs` and has no dependency on any provider crate. Telegram locators are carried as opaque bytes and validated only by the adapter if present. CI runs the whole recovery test suite in a build with the `telegram` feature **off** (INV-29), so recovery is proven to work with Telegram unavailable.

## Alternatives considered
- SQLite file as the backup: not portable across schema changes, not streamable, harder to validate.
- Single JSON document: not streamable at 500K assets.
- Zip with many files: more complex to authenticate as a whole.
- Store the manifest only on Telegram: violates independence from Telegram (the spec says not to treat message history as a metadata database).
- Incremental journal instead of snapshot: better recovery point objective but more complex. Deferred. The generation counter and `previous_manifest_id` leave room for it.

## Consequences
- Positive: portable, authenticated, testable (INV-15), bounded memory.
- Negative: snapshot RPO. Another format to version and fuzz.

## Validation
- Property: export then import into an empty database equals the original (identity, tree, tags, hashes, locators).
- Negative: truncated, bit-flipped, wrong key, oversize, deeply nested, cyclic folders, duplicate ids, unknown major version.
- Fuzz the parser.
- Cross-platform: export on Windows, import on Android and the reverse.

## Open questions
- Whether `audit_events` are exported (leaning: no, they are device-local).
- Exact marker format for the salvage path (ADR-0013).
