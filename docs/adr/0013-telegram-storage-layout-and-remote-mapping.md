# ADR-0013: Telegram storage layout and remote mapping

Status: Proposed. AQ-02 approved (Telegram identifiers move into an adapter table) and AQ-10 approved (local previews). Applies only if gate G-2 passes. Requirement from you: all provider-specific identifiers stay outside the domain model.
Locked decisions touched: LD-05 (no topics per folder), P-01, INV-01, INV-24 (proposed), spec §9

## Context
The spec places `remote_chat_id`, `remote_message_id` and `remote_file_id` in the domain `StorageObject`, which conflicts with provider independence. It says to use a private channel with one message per file, to persist channel, message and TDLib file ids, not to trust TDLib file ids to stay valid, and to re-resolve from the message when needed. Encryption adds a requirement that Telegram must not learn file names or content.

## Decision

### Domain stays clean
`StorageObject` stores an opaque `provider_locator` (versioned bytes owned by the adapter). The Telegram adapter keeps its own table:

```text
telegram_remote_objects(
  storage_object_id PK/FK, account_ref, chat_id, message_id,
  remote_file_id, remote_unique_id, tdlib_file_id (cache only, may be stale),
  remote_size, uploaded_at, last_seen_at, is_encrypted )
```

The locator encodes `(account_ref, chat_id, message_id)` and a version. Resolution always goes **locator → `getMessage` → current file reference**. TDLib file ids are treated as a cache and refreshed from the message on failure (expired references). The table is rebuildable from the locator plus the channel and is exported through the locator in the manifest.

### Container
- A private **channel** created by or selected by the user with explicit consent (API Terms §1.4). One channel per Telegram account by default. The user can choose another existing channel. Channel creation uses `createNewSupergroupChat(is_channel = true)`.
- No topic per folder (LD-05).
- Alternative considered: **Saved Messages**. It needs no channel creation, but mixes with the user's personal content and has no channel semantics. Left as a possible option in the S-04 report, not the default.

### Message format
One message per storage object, sent as a **document** (not as photo or video, so Telegram does not recompress or transform content, to be confirmed in S-04). One document per message.

| Mode | Remote filename | Caption |
|---|---|---|
| Unencrypted | Original filename | `pcs:1 a=<asset_id> v=<version> m=<marker>` plus the optional user description |
| Encrypted | Opaque random token with `.pcse` | `pcs:1 m=<marker>` only. The marker is a random token and is not derived from content. |

- The marker is created before upload (ADR-0011) and stored in the intent. It is the reconciliation key and the salvage key.
- In encrypted mode no filename, MIME type, hash or asset id appears remotely. The real name lives in the catalog and the manifest.
- The caption format is versioned (`pcs:1`), so the salvage reader can ignore unknown versions.

### Discovery and reconciliation
- Initial indexing: page `getChatHistory` (bounded batch size) and persist the last message id.
- Marker search: `searchChatMessages` over captions, with a settle delay (S-04 measures reliability).
- Deletions: detected through the update stream and periodic range reconcile (`getMessages` by id range).
- Messages without a PCS marker are "foreign" and are never adopted automatically.

### Limits and behavior
- Upload limit read at runtime (ADR-0008).
- Concurrency default: 2 simultaneous uploads and 3 downloads, configurable and adaptive to FLOOD_WAIT. Values to be tuned in S-04.
- FLOOD_WAIT: honor the returned wait time and propagate as `RateLimited{wait}`.
- Remote delete: `deleteMessages`, always an explicit scope operation (INV-10). `revoke` semantics checked in S-04.

### TDLib state
- TDLib's database and files directories live under the app-private directory. The database encryption key is stored in the keystore.
- After a verified download, the file is moved into the PCS cache and removed from TDLib's store.

### Previews
Encrypted objects have no remote previews. Previews are generated locally after decryption, with the temp-file, cache and leakage rules in ADR-0017 (AQ-10 approved). Telegram-generated thumbnails are used only for unencrypted objects, and only if S-04 shows they are reliably available.

## Alternatives considered
| Option | Verdict |
|---|---|
| Keep Telegram ids in the domain as the spec says | Conflicts with P-01, INV-01, rule 3. Rejected (needs your approval to deviate). |
| One channel per logical folder or topic per folder | Rejected by LD-05. |
| Rely on TDLib file ids long term | Spec says not to. |
| Put the asset id and hash in the caption always | Leaks metadata in encrypted mode. Rejected. |
| Store metadata JSON as a pinned message | A form of using history as a database, which the spec rejects. The encrypted manifest (ADR-0009) is the only metadata object, and it is optional. |

## Consequences
- Positive: provider independence, safe encryption, reconstructible mapping.
- Negative: an adapter-owned table and locator versioning to maintain. Marker search reliability is a dependency.

## Validation
S-04 on test DCs: send documents, verify no transformation (size and hash after download), re-resolve after clearing TDLib's cache, marker search timing and reliability, history paging, and deletion detection.

## Open questions
- Message count and channel limits [UNVERIFIED].
- Whether to pin a manifest message (only if it does not interfere with channel behavior).
