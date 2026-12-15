-- Migration 3 (M2): storage-object trash state and reference, one catalog row per provider location,
-- owner case policy (C-4, C-5, O-1).
-- IMMUTABLE once released. Its checksum is pinned by a test.
--
-- Table rebuild following SQLite's documented procedure. The runner executes this migration with
-- foreign keys disabled (the pragma cannot change inside a transaction) and requires
-- PRAGMA foreign_key_check to report nothing before COMMIT.
-- StorageObject still has NO folder or entry columns (INV-31).

CREATE TABLE storage_objects_v3 (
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
  state             TEXT NOT NULL CHECK (state IN ('PENDING','PRESENT','MISSING','UNKNOWN','TRASHED','DELETING','DELETED')),
  verification      TEXT NOT NULL CHECK (verification IN ('UNVERIFIED','VERIFIED_SIZE','VERIFIED_HASH','FAILED')),
  verified_at       INTEGER,
  created_at        INTEGER NOT NULL,
  updated_at        INTEGER NOT NULL,
  revision          INTEGER NOT NULL,
  trash_ref         BLOB,
  CHECK ((encryption_mode = 'NONE' AND key_id IS NULL AND wrapped_dek IS NULL)
      OR (encryption_mode = 'PCS_ENVELOPE_V1' AND key_id IS NOT NULL AND wrapped_dek IS NOT NULL AND wrap_nonce IS NOT NULL)),
  -- A trashed object always knows where its trash item is.
  CHECK (state <> 'TRASHED' OR trash_ref IS NOT NULL)
);

INSERT INTO storage_objects_v3 (
  storage_object_id, asset_id, asset_version, provider_id, locator, locator_version, layout, size_bytes,
  plaintext_hash, payload_hash, encryption_mode, key_id, scheme_version, envelope_version, wrap_nonce,
  wrapped_dek, intent_marker, state, verification, verified_at, created_at, updated_at, revision, trash_ref)
SELECT
  storage_object_id, asset_id, asset_version, provider_id, locator, locator_version, layout, size_bytes,
  plaintext_hash, payload_hash, encryption_mode, key_id, scheme_version, envelope_version, wrap_nonce,
  wrapped_dek, intent_marker, state, verification, verified_at, created_at, updated_at, revision, NULL
FROM storage_objects;

DROP TABLE storage_objects;
ALTER TABLE storage_objects_v3 RENAME TO storage_objects;

CREATE INDEX ix_obj_asset ON storage_objects(asset_id, state);
CREATE INDEX ix_obj_provider ON storage_objects(provider_id, state);
-- One catalog row per physical location of a provider: makes import idempotent.
CREATE UNIQUE INDEX ux_obj_provider_locator ON storage_objects(provider_id, locator) WHERE locator IS NOT NULL;

CREATE TABLE owner_settings (
  owner_id    BLOB PRIMARY KEY REFERENCES owners(owner_id),
  case_policy TEXT NOT NULL CHECK (case_policy IN ('INSENSITIVE','SENSITIVE')),
  updated_at  INTEGER NOT NULL
);
