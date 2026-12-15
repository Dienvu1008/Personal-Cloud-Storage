-- Migration 2: conflicts, key generations and chain, nonce ledger, recovery state, audit log.
-- IMMUTABLE once released. Its SHA-256 is pinned by a test.

CREATE TABLE conflicts (
  conflict_id       BLOB PRIMARY KEY CHECK (length(conflict_id) = 16),
  asset_id          BLOB REFERENCES file_assets(asset_id),
  storage_object_id BLOB REFERENCES storage_objects(storage_object_id),
  provider_id       BLOB REFERENCES storage_providers(provider_id),
  kind              TEXT NOT NULL,
  state             TEXT NOT NULL CHECK (state IN ('OPEN','RESOLVED','DISMISSED')),
  detected_at       INTEGER NOT NULL,
  resolved_at       INTEGER,
  details           TEXT NOT NULL
);
CREATE INDEX ix_conflict_open ON conflicts(state, kind);

CREATE TABLE key_generations (
  key_id         BLOB PRIMARY KEY CHECK (length(key_id) = 16),
  scheme_version INTEGER NOT NULL,
  fingerprint    BLOB NOT NULL CHECK (length(fingerprint) = 8),
  state          TEXT NOT NULL CHECK (state IN ('ACTIVE','RETIRED')),
  created_at     INTEGER NOT NULL
);

CREATE TABLE key_chain (
  old_key_id      BLOB NOT NULL REFERENCES key_generations(key_id),
  new_key_id      BLOB NOT NULL REFERENCES key_generations(key_id),
  nonce           BLOB NOT NULL CHECK (length(nonce) = 12),
  wrapped_old_kek BLOB NOT NULL,
  created_at      INTEGER NOT NULL,
  PRIMARY KEY (old_key_id, new_key_id)
);

-- Nonce ledger: a (key, nonce) pair can be claimed once, ever (ADR-0010 section 3).
CREATE TABLE key_wrap_nonces (
  key_id BLOB NOT NULL,
  nonce  BLOB NOT NULL CHECK (length(nonce) = 12),
  PRIMARY KEY (key_id, nonce)
) WITHOUT ROWID;

CREATE TABLE key_meta (
  id             INTEGER PRIMARY KEY CHECK (id = 1),
  recovery_state TEXT NOT NULL CHECK (recovery_state IN ('NOT_CONFIGURED','KEY_GENERATED','CONFIRMED','NEEDS_ATTENTION')),
  active_key_id  BLOB,
  confirmed_at   INTEGER
);

CREATE TABLE audit_events (
  id     INTEGER PRIMARY KEY AUTOINCREMENT,
  at     INTEGER NOT NULL,
  action TEXT NOT NULL,
  target TEXT NOT NULL,
  detail TEXT NOT NULL
);
