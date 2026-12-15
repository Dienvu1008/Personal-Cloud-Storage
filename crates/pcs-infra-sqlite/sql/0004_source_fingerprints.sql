-- Migration 4 (M2.5): source metadata for fast rescans of imported files (D-4).
-- IMMUTABLE once released. Its checksum is pinned by a test.
--
-- One row per imported storage object. It records what the file system reported when the file was
-- last hashed, and when the catalog last saw that metadata. It is catalog freshness only: matching
-- metadata does NOT prove unchanged content. Content verification stays in
-- storage_objects.verification and verified_at.

CREATE TABLE source_fingerprints (
  storage_object_id BLOB PRIMARY KEY REFERENCES storage_objects(storage_object_id),
  size_bytes        INTEGER NOT NULL CHECK (size_bytes >= 0),
  -- Modification time in nanoseconds since the Unix epoch, when the file system reports one.
  modified_ns       INTEGER,
  -- Platform identity or extra metadata (Unix: device and inode; Windows: creation time).
  identity          BLOB,
  -- When a scan last observed exactly this metadata (milliseconds since the Unix epoch).
  observed_at       INTEGER NOT NULL
);
