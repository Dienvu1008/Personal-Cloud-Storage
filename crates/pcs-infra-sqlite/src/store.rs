use crate::migrate::{self, Migration, MigrationError, MigrationReport, MIGRATIONS};
use crate::rows::{map_err, SqliteRepos};
use pcs_domain::KeyId;
use pcs_ports::{NonceLedger, RepoError, Repos, Store};
use rusqlite::{Connection, OpenFlags, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreOpenError {
    #[error(transparent)]
    Migration(#[from] MigrationError),
    #[error("database error: {0}")]
    Db(String),
    #[error("foreign key enforcement could not be enabled")]
    ForeignKeysOff,
}

/// One writer connection (single logical writer, INV-30) and one read-only connection (ADR-0018 C-8).
#[derive(Debug)]
pub struct SqliteStore {
    path: PathBuf,
    writer: Mutex<Connection>,
    reader: Mutex<Connection>,
}

fn configure(conn: &Connection) -> Result<(), StoreOpenError> {
    let db = |e: rusqlite::Error| StoreOpenError::Db(e.to_string());
    conn.busy_timeout(std::time::Duration::from_millis(5000))
        .map_err(db)?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = FULL;")
        .map_err(db)?;
    let fk: i64 = conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .map_err(db)?;
    if fk != 1 {
        return Err(StoreOpenError::ForeignKeysOff);
    }
    Ok(())
}

impl SqliteStore {
    pub fn open(path: &Path, now_ms: i64) -> Result<(Self, MigrationReport), StoreOpenError> {
        Self::open_with(path, MIGRATIONS, now_ms)
    }

    pub fn open_with(
        path: &Path,
        migrations: &[Migration],
        now_ms: i64,
    ) -> Result<(Self, MigrationReport), StoreOpenError> {
        let mut w = Connection::open(path).map_err(|e| StoreOpenError::Db(e.to_string()))?;
        let _mode: String = w
            .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
            .map_err(|e| StoreOpenError::Db(e.to_string()))?;
        configure(&w)?;
        let report = migrate::migrate(&mut w, Some(path), migrations, now_ms)?;
        let r = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|e| StoreOpenError::Db(e.to_string()))?;
        r.busy_timeout(std::time::Duration::from_millis(5000))
            .map_err(|e| StoreOpenError::Db(e.to_string()))?;
        Ok((
            Self {
                path: path.to_path_buf(),
                writer: Mutex::new(w),
                reader: Mutex::new(r),
            },
            report,
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Runs `PRAGMA integrity_check` and `foreign_key_check` on the live database.
    pub fn integrity_report(&self) -> Result<Vec<String>, RepoError> {
        let g = self
            .writer
            .lock()
            .map_err(|_| RepoError::Storage("writer lock poisoned".into()))?;
        let mut out = vec![];
        let ic: String = g
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .map_err(map_err)?;
        if ic != "ok" {
            out.push(format!("integrity_check: {ic}"));
        }
        let mut st = g.prepare("PRAGMA foreign_key_check").map_err(map_err)?;
        let n = st.query_map([], |_| Ok(())).map_err(map_err)?.count();
        if n > 0 {
            out.push(format!("foreign_key_check: {n} violations"));
        }
        Ok(out)
    }

    pub fn schema_version(&self) -> Result<u32, RepoError> {
        let g = self
            .writer
            .lock()
            .map_err(|_| RepoError::Storage("writer lock poisoned".into()))?;
        migrate::current_version(&g).map_err(|e| RepoError::Storage(e.to_string()))
    }

    /// Names of all columns of a table. Used by tests that prove structural invariants (INV-31).
    pub fn table_columns(&self, table: &str) -> Result<Vec<String>, RepoError> {
        let g = self
            .writer
            .lock()
            .map_err(|_| RepoError::Storage("writer lock poisoned".into()))?;
        let mut st = g
            .prepare(&format!("PRAGMA table_info({table})"))
            .map_err(map_err)?;
        let rows = st
            .query_map([], |r| r.get::<_, String>(1))
            .map_err(map_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(map_err)
    }

    /// Online backup of the live database (SQLite backup API) with verification of the copy.
    pub fn backup_to(&self, dest: &Path) -> Result<(), MigrationError> {
        let g = self
            .writer
            .lock()
            .map_err(|_| MigrationError::Backup("writer lock poisoned".into()))?;
        migrate::backup_and_verify(&g, dest)
    }
}

impl Store for SqliteStore {
    fn read(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        let guard = self
            .reader
            .lock()
            .map_err(|_| RepoError::Storage("reader lock poisoned".into()))?;
        let tx = guard.unchecked_transaction().map_err(map_err)?;
        let repos = SqliteRepos::new(&tx);
        f(&repos)
    }

    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.write_at(f, false)
    }
    fn write_rederivable(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.write_at(f, true)
    }
}
impl SqliteStore {
    /// One write transaction. `relaxed`: the commit does not fsync (`synchronous = NORMAL`). In WAL
    /// mode that cannot corrupt the database: an operating-system crash or power loss can lose the
    /// latest relaxed commits, and a later durable commit fsyncs the whole log, earlier relaxed
    /// commits included. The setting is put back to FULL after every transaction.
    fn write_at(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
        relaxed: bool,
    ) -> Result<(), RepoError> {
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| RepoError::Storage("writer lock poisoned".into()))?;
        if relaxed {
            guard
                .execute_batch("PRAGMA synchronous = NORMAL")
                .map_err(map_err)?;
        }
        let outcome = (|| {
            let tx = guard
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(map_err)?;
            let result = {
                let repos = SqliteRepos::new(&tx);
                f(&repos)
            };
            match result {
                Ok(()) => tx.commit().map_err(map_err),
                Err(e) => Err(e), // dropping `tx` rolls back
            }
        })();
        if relaxed {
            // Always restored, also after an error, so no later transaction is silently relaxed.
            let restored = guard
                .execute_batch("PRAGMA synchronous = FULL")
                .map_err(map_err);
            return outcome.and(restored);
        }
        outcome
    }
}

/// Nonce ledger backed by the `key_wrap_nonces` table (`UNIQUE(key_id, nonce)`).
#[derive(Debug, Clone)]
pub struct SqliteNonceLedger(pub Arc<SqliteStore>);

impl NonceLedger for SqliteNonceLedger {
    fn claim(&self, key_id: KeyId, nonce: &[u8]) -> Result<bool, String> {
        let mut claimed = false;
        self.0
            .write(&mut |r| {
                claimed = r.claim_wrap_nonce(key_id, nonce)?;
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        Ok(claimed)
    }
}
