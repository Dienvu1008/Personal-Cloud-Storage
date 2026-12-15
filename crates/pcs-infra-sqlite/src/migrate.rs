//! Forward-only migrations with checksums, backup-before-migrate and verified backups (INV-13, rule 10).
use rusqlite::{backup::Backup, Connection, OpenFlags};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;

#[derive(Clone, Copy, Debug)]
pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
    /// Table rebuild: run with foreign keys disabled and verify them before commit.
    /// Not part of the checksum (the checksum covers the SQL text only).
    pub foreign_keys_off: bool,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial",
        sql: include_str!("../sql/0001_initial.sql"),
        foreign_keys_off: false,
    },
    Migration {
        version: 2,
        name: "keys_conflicts_audit",
        sql: include_str!("../sql/0002_keys_conflicts_audit.sql"),
        foreign_keys_off: false,
    },
    Migration {
        version: 3,
        name: "trash_state_locator_unique_case_policy",
        sql: include_str!("../sql/0003_trash_state_locator_unique_case_policy.sql"),
        foreign_keys_off: true,
    },
    Migration {
        version: 4,
        name: "source_fingerprints",
        sql: include_str!("../sql/0004_source_fingerprints.sql"),
        foreign_keys_off: false,
    },
];

#[derive(Debug, Error)]
pub enum MigrationError {
    #[error(
        "database is at schema version {found}, newer than this application supports ({supported})"
    )]
    DatabaseNewerThanApp { found: u32, supported: u32 },
    #[error("migration {version} ({name}) was modified after it was applied")]
    ChecksumMismatch { version: u32, name: String },
    #[error("migration {version} ({name}) failed and was rolled back: {reason}")]
    Failed {
        version: u32,
        name: String,
        reason: String,
    },
    #[error("backup failed: {0}")]
    Backup(String),
    #[error("restore failed: {0}")]
    Restore(String),
    #[error("database error: {0}")]
    Db(String),
}

impl From<rusqlite::Error> for MigrationError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

pub fn checksum(sql: &str) -> String {
    // FNV-1a 64 over the text with normalized line endings. Not a security hash; it detects edits.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in sql.replace("\r\n", "\n").bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    let mut s = String::new();
    let _ = write!(s, "{h:016x}");
    s
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationReport {
    pub from_version: u32,
    pub to_version: u32,
    pub applied: Vec<u32>,
    pub backup_path: Option<PathBuf>,
}

pub fn current_version(conn: &Connection) -> Result<u32, MigrationError> {
    ensure_table(conn)?;
    let v: Option<u32> = conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
        r.get(0)
    })?;
    Ok(v.unwrap_or(0))
}

fn ensure_table(conn: &Connection) -> Result<(), MigrationError> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL);")?;
    Ok(())
}

/// Applies pending migrations. For file databases with a pending migration on an existing schema,
/// takes and verifies a backup first. Each migration runs in its own transaction, so a failure rolls back cleanly.
pub fn migrate(
    conn: &mut Connection,
    db_path: Option<&Path>,
    migrations: &[Migration],
    now_ms: i64,
) -> Result<MigrationReport, MigrationError> {
    ensure_table(conn)?;
    let supported = migrations.iter().map(|m| m.version).max().unwrap_or(0);
    let current = current_version(conn)?;
    if current > supported {
        return Err(MigrationError::DatabaseNewerThanApp {
            found: current,
            supported,
        });
    }
    // Applied migrations must be unchanged.
    for m in migrations.iter().filter(|m| m.version <= current) {
        let stored: Option<String> = conn
            .query_row(
                "SELECT checksum FROM schema_migrations WHERE version = ?1",
                [m.version],
                |r| r.get(0),
            )
            .ok();
        if stored.as_deref() != Some(checksum(m.sql).as_str()) {
            return Err(MigrationError::ChecksumMismatch {
                version: m.version,
                name: m.name.into(),
            });
        }
    }
    let pending: Vec<&Migration> = migrations.iter().filter(|m| m.version > current).collect();
    let mut report = MigrationReport {
        from_version: current,
        to_version: current,
        applied: vec![],
        backup_path: None,
    };
    if pending.is_empty() {
        return Ok(report);
    }
    if current > 0 {
        if let Some(path) = db_path {
            let bp = backup_path_for(path, current, supported);
            backup_and_verify(conn, &bp)?;
            report.backup_path = Some(bp);
        }
    }
    for m in pending {
        let outcome = apply_one(conn, m, now_ms);
        // Foreign keys are always switched back on and verified, whatever the outcome.
        if m.foreign_keys_off {
            restore_foreign_keys(conn)?;
        }
        match outcome {
            Ok(()) => {
                report.applied.push(m.version);
                report.to_version = m.version;
            }
            Err(reason) => {
                return Err(MigrationError::Failed {
                    version: m.version,
                    name: m.name.into(),
                    reason,
                });
            }
        }
    }
    Ok(report)
}

/// Runs one migration in its own transaction. On error the transaction is rolled back.
///
/// `foreign_keys_off` migrations follow SQLite's documented table-rebuild procedure: foreign keys
/// are disabled before the transaction (the pragma has no effect inside one), and
/// `PRAGMA foreign_key_check` must report nothing before the transaction commits.
fn apply_one(conn: &mut Connection, m: &Migration, now_ms: i64) -> Result<(), String> {
    if m.foreign_keys_off {
        conn.execute_batch("PRAGMA foreign_keys = OFF;")
            .map_err(|e| e.to_string())?;
    }
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute_batch(m.sql).map_err(|e| e.to_string())?;
    if m.foreign_keys_off {
        let violations = {
            let mut st = tx
                .prepare("PRAGMA foreign_key_check")
                .map_err(|e| e.to_string())?;
            let n = st
                .query_map([], |_| Ok(()))
                .map_err(|e| e.to_string())?
                .count();
            n
        };
        if violations > 0 {
            return Err(format!(
                "foreign_key_check reported {violations} violations"
            ));
        }
    }
    tx.execute(
        "INSERT INTO schema_migrations(version, name, checksum, applied_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![m.version, m.name, checksum(m.sql), now_ms],
    )
    .map_err(|e| e.to_string())?;
    tx.commit().map_err(|e| e.to_string())
}

fn restore_foreign_keys(conn: &Connection) -> Result<(), MigrationError> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    let on: i64 = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
    if on != 1 {
        return Err(MigrationError::Db(
            "foreign keys could not be re-enabled after a migration".into(),
        ));
    }
    Ok(())
}

pub fn backup_path_for(db: &Path, from: u32, to: u32) -> PathBuf {
    let mut name = db
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "catalog.db".into());
    let _ = write!(name, ".pre-migrate-v{from}-to-v{to}.bak");
    db.with_file_name(name)
}

/// Online backup through SQLite's backup API, then `integrity_check` on the copy.
pub fn backup_and_verify(src: &Connection, dest: &Path) -> Result<(), MigrationError> {
    if dest.exists() {
        return Err(MigrationError::Backup(format!(
            "{} already exists; refusing to overwrite",
            dest.display()
        )));
    }
    {
        let mut dst = Connection::open(dest).map_err(|e| MigrationError::Backup(e.to_string()))?;
        let b = Backup::new(src, &mut dst).map_err(|e| MigrationError::Backup(e.to_string()))?;
        b.run_to_completion(256, Duration::from_millis(0), None)
            .map_err(|e| MigrationError::Backup(e.to_string()))?;
    }
    verify_database(dest)
        .map_err(|e| MigrationError::Backup(format!("backup failed verification: {e}")))
}

/// `PRAGMA integrity_check` and `foreign_key_check` on a database file opened read-only.
pub fn verify_database(path: &Path) -> Result<(), String> {
    let c = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| e.to_string())?;
    let ic: String = c
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if ic != "ok" {
        return Err(format!("integrity_check: {ic}"));
    }
    let mut st = c
        .prepare("PRAGMA foreign_key_check")
        .map_err(|e| e.to_string())?;
    let n = st
        .query_map([], |_| Ok(()))
        .map_err(|e| e.to_string())?
        .count();
    if n > 0 {
        return Err(format!("foreign_key_check reported {n} violations"));
    }
    Ok(())
}

/// Replaces `db` with a verified backup. The damaged file is kept next to it with a `.damaged` suffix, never deleted.
pub fn restore_from_backup(backup: &Path, db: &Path) -> Result<PathBuf, MigrationError> {
    verify_database(backup)
        .map_err(|e| MigrationError::Restore(format!("backup is not valid: {e}")))?;
    let mut damaged = db.as_os_str().to_owned();
    damaged.push(".damaged");
    let damaged = PathBuf::from(damaged);
    if damaged.exists() {
        return Err(MigrationError::Restore(format!(
            "{} already exists",
            damaged.display()
        )));
    }
    for ext in ["-wal", "-shm"] {
        let mut s = db.as_os_str().to_owned();
        s.push(ext);
        let side = PathBuf::from(s);
        if side.exists() {
            let mut d = side.as_os_str().to_owned();
            d.push(".damaged");
            std::fs::rename(&side, PathBuf::from(d))
                .map_err(|e| MigrationError::Restore(e.to_string()))?;
        }
    }
    if db.exists() {
        std::fs::rename(db, &damaged).map_err(|e| MigrationError::Restore(e.to_string()))?;
    }
    std::fs::copy(backup, db).map_err(|e| MigrationError::Restore(e.to_string()))?;
    verify_database(db).map_err(|e| {
        MigrationError::Restore(format!("restored database failed verification: {e}"))
    })?;
    Ok(damaged)
}
