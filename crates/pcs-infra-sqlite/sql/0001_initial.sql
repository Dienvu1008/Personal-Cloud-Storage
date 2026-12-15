-- Migration 1: owners, providers, catalog, storage objects, transfer jobs.
-- IMMUTABLE once released. Its SHA-256 is pinned by a test. Add a new migration instead of editing this file.
-- StorageObject has NO folder or entry columns (INV-31). FileAsset has no folder and no display name (ADR-0014).

CREATE TABLE owners (
  owner_id     BLOB PRIMARY KEY CHECK (length(owner_id) = 16),
  display_name TEXT NOT NULL,
  created_at   INTEGER NOT NULL,
  updated_at   INTEGER NOT NULL,
  revision     INTEGER NOT NULL
);

CREATE TABLE accounts (
  account_id    BLOB PRIMARY KEY CHECK (length(account_id) = 16),
  owner_id      BLOB NOT NULL REFERENCES owners(owner_id),
  provider_type TEXT NOT NULL CHECK (provider_type IN ('LOCAL_DISK','TELEGRAM')),
  external_ref  TEXT NOT NULL,
  display_name  TEXT NOT NULL,
  status        TEXT NOT NULL CHECK (status IN ('ACTIVE','AUTH_REQUIRED','DISABLED','REMOVED')),
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL,
  revision      INTEGER NOT NULL,
  UNIQUE (owner_id, provider_type, external_ref)
);

CREATE TABLE storage_providers (
  provider_id       BLOB PRIMARY KEY CHECK (length(provider_id) = 16),
  account_id        BLOB NOT NULL REFERENCES accounts(account_id),
  provider_type     TEXT NOT NULL CHECK (provider_type IN ('LOCAL_DISK','TELEGRAM')),
  display_name      TEXT NOT NULL,
  connection_status TEXT NOT NULL CHECK (connection_status IN ('CONNECTED','OFFLINE','ERROR','DISABLED')),
  configuration_ref TEXT NOT NULL,
  encryption_policy TEXT NOT NULL DEFAULT 'OFF' CHECK (encryption_policy IN ('OFF','ON_FOR_NEW_UPLOADS','PER_UPLOAD_PROMPT')),
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL,
  revision          INTEGER NOT NULL
);

CREATE TABLE folders (
  folder_id        BLOB PRIMARY KEY CHECK (length(folder_id) = 16),
  owner_id         BLOB NOT NULL REFERENCES owners(owner_id),
  parent_folder_id BLOB REFERENCES folders(folder_id),
  name             TEXT NOT NULL,
  name_normalized  TEXT NOT NULL,
  created_at       INTEGER NOT NULL,
  updated_at       INTEGER NOT NULL,
  deleted_at       INTEGER,
  revision         INTEGER NOT NULL
);
CREATE UNIQUE INDEX ux_folder_sibling ON folders(parent_folder_id, name_normalized)
  WHERE deleted_at IS NULL AND parent_folder_id IS NOT NULL;
CREATE UNIQUE INDEX ux_folder_root ON folders(owner_id) WHERE parent_folder_id IS NULL;

CREATE TABLE file_assets (
  asset_id       BLOB PRIMARY KEY CHECK (length(asset_id) = 16),
  owner_id       BLOB NOT NULL REFERENCES owners(owner_id),
  original_name  TEXT NOT NULL,
  extension      TEXT NOT NULL,
  mime_type      TEXT NOT NULL,
  size_bytes     INTEGER NOT NULL CHECK (size_bytes >= 0),
  plaintext_hash BLOB CHECK (plaintext_hash IS NULL OR length(plaintext_hash) = 32),
  hash_algo      TEXT NOT NULL DEFAULT 'SHA256',
  version        INTEGER NOT NULL CHECK (version >= 1),
  status         TEXT NOT NULL CHECK (status IN ('IMPORTING','ACTIVE','TRASHED','PURGED')),
  created_at     INTEGER NOT NULL,
  updated_at     INTEGER NOT NULL,
  deleted_at     INTEGER,
  revision       INTEGER NOT NULL
);

CREATE TABLE file_entries (
  entry_id         BLOB PRIMARY KEY CHECK (length(entry_id) = 16),
  owner_id         BLOB NOT NULL REFERENCES owners(owner_id),
  asset_id         BLOB NOT NULL REFERENCES file_assets(asset_id),
  parent_folder_id BLOB NOT NULL REFERENCES folders(folder_id),
  name             TEXT NOT NULL,
  name_normalized  TEXT NOT NULL,
  entry_kind       TEXT NOT NULL CHECK (entry_kind IN ('PRIMARY','REFERENCE')),
  status           TEXT NOT NULL CHECK (status IN ('ACTIVE','TRASHED','PURGED')),
  created_at       INTEGER NOT NULL,
  updated_at       INTEGER NOT NULL,
  deleted_at       INTEGER,
  revision         INTEGER NOT NULL
);
CREATE UNIQUE INDEX ux_entry_sibling ON file_entries(parent_folder_id, name_normalized) WHERE status = 'ACTIVE';
CREATE INDEX ix_entry_list ON file_entries(parent_folder_id, status, name_normalized, entry_id);
CREATE INDEX ix_entry_asset ON file_entries(asset_id, status);

CREATE TABLE storage_objects (
  storage_object_id BLOB PRIMARY KEY CHECK (length(storage_object_id) = 16),
  asset_id          BLOB NOT NULL REFERENCES file_assets(asset_id),
  asset_version     INTEGER NOT NULL,
  provider_id       BLOB NOT NULL REFERENCES storage_providers(provider_id),
  locator           BLOB,
  locator_version   INTEGER NOT NULL,
  layout            TEXT NOT NULL CHECK (layout IN ('WHOLE')),
  size_bytes        INTEGER NOT NULL CHECK (size_bytes >= 0),
  plaintext_hash    BLOB NOT NULL CHECK (length(plaintext_hash) = 32),
  payload_hash      BLOB CHECK (payload_hash IS NULL OR length(payload_hash) = 32),
  encryption_mode   TEXT NOT NULL CHECK (encryption_mode IN ('NONE','PCS_ENVELOPE_V1')),
  key_id            BLOB CHECK (key_id IS NULL OR length(key_id) = 16),
  scheme_version    INTEGER,
  envelope_version  INTEGER,
  wrap_nonce        BLOB,
  wrapped_dek       BLOB,
  intent_marker     TEXT NOT NULL UNIQUE,
  state             TEXT NOT NULL CHECK (state IN ('PENDING','PRESENT','MISSING','UNKNOWN','DELETING','DELETED')),
  verification      TEXT NOT NULL CHECK (verification IN ('UNVERIFIED','VERIFIED_SIZE','VERIFIED_HASH','FAILED')),
  verified_at       INTEGER,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL,
  revision          INTEGER NOT NULL,
  CHECK ((encryption_mode = 'NONE' AND key_id IS NULL AND wrapped_dek IS NULL)
      OR (encryption_mode = 'PCS_ENVELOPE_V1' AND key_id IS NOT NULL AND wrapped_dek IS NOT NULL AND wrap_nonce IS NOT NULL))
);
CREATE INDEX ix_obj_asset ON storage_objects(asset_id, state);
CREATE INDEX ix_obj_provider ON storage_objects(provider_id, state);

CREATE TABLE transfer_jobs (
  job_id                  BLOB PRIMARY KEY CHECK (length(job_id) = 16),
  asset_id                BLOB NOT NULL REFERENCES file_assets(asset_id),
  asset_version           INTEGER NOT NULL,
  operation               TEXT NOT NULL CHECK (operation IN ('UPLOAD','DOWNLOAD','VERIFY','DELETE_REMOTE')),
  source_object_id        BLOB,
  destination_provider_id BLOB,
  target_object_id        BLOB,
  target_path             TEXT,
  idempotency_key         TEXT NOT NULL,
  retry_of                BLOB,
  lifecycle               TEXT NOT NULL CHECK (lifecycle IN ('ACTIVE','COMPLETED','FAILED','CANCELLED')),
  phase                   TEXT NOT NULL CHECK (phase IN ('QUEUED','PREPARING','TRANSFERRING','VERIFYING')),
  exec_state              TEXT NOT NULL CHECK (exec_state IN ('RUNNABLE','RUNNING','PAUSED','SUSPENDED','CANCELLING')),
  suspend_reasons         INTEGER NOT NULL,
  failure_class           TEXT NOT NULL CHECK (failure_class IN ('NONE','RETRYABLE','RATE_LIMITED','PERMANENT','EXHAUSTED')),
  error_code              TEXT,
  attempt                 INTEGER NOT NULL,
  max_attempts            INTEGER NOT NULL,
  next_attempt_at         INTEGER,
  remote_outcome          TEXT NOT NULL CHECK (remote_outcome IN ('NOT_STARTED','IN_FLIGHT','CONFIRMED_PRESENT','CONFIRMED_ABSENT','DUPLICATE_FOUND')),
  reconciliation          TEXT NOT NULL CHECK (reconciliation IN ('NONE','REQUIRED','RUNNING','DONE')),
  priority                INTEGER NOT NULL,
  progress_bytes          INTEGER NOT NULL,
  total_bytes             INTEGER NOT NULL,
  lease_id                TEXT,
  lease_expires_at        INTEGER,
  created_at              INTEGER NOT NULL,
  updated_at              INTEGER NOT NULL,
  -- Guard G-1 as a database constraint: an in-flight upload that is not running awaits reconciliation.
  CHECK (NOT (operation = 'UPLOAD' AND lifecycle = 'ACTIVE' AND remote_outcome = 'IN_FLIGHT'
              AND exec_state <> 'RUNNING' AND reconciliation NOT IN ('REQUIRED','RUNNING'))),
  -- Guard G-4: never terminal while the remote outcome is unknown.
  CHECK (NOT (operation = 'UPLOAD' AND lifecycle <> 'ACTIVE' AND remote_outcome = 'IN_FLIGHT'))
);
-- At most one ACTIVE job per idempotency key (duplicate-upload prevention, layer 1).
CREATE UNIQUE INDEX ux_job_active_key ON transfer_jobs(idempotency_key) WHERE lifecycle = 'ACTIVE';
CREATE INDEX ix_job_state ON transfer_jobs(lifecycle, exec_state, lease_expires_at);

CREATE TABLE transfer_events (
  seq        INTEGER PRIMARY KEY AUTOINCREMENT,
  job_id     BLOB NOT NULL REFERENCES transfer_jobs(job_id),
  event      TEXT NOT NULL,
  from_state TEXT NOT NULL,
  to_state   TEXT NOT NULL,
  at         INTEGER NOT NULL
);
CREATE INDEX ix_transfer_events_job ON transfer_events(job_id, seq);
