//! Repository interfaces. The SQLite implementation lives only in `pcs-infra-sqlite` (ADR-0005).
//! Use cases run inside `Store::write`, which is one transaction (INV-12: provider calls never run inside).
use pcs_domain::catalog::{FileAsset, FileEntry, Folder, Owner};
use pcs_domain::conflict::Conflict;
use pcs_domain::enums::*;
use pcs_domain::security::{ChainEntry, KeyGeneration, RecoveryStatus};
use pcs_domain::snapshot::Snapshot;
use pcs_domain::storage::{Account, ProviderLocator, SourceState, StorageObject, StorageProvider};
use pcs_domain::transfer::TransferJob;
use pcs_domain::{
    AssetId, EntryId, FolderId, JobId, KeyId, Millis, OwnerId, ProviderId, StorageObjectId,
};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RepoError {
    #[error("{0} not found")]
    NotFound(&'static str),
    #[error("uniqueness violated: {0}")]
    Duplicate(String),
    #[error("constraint violated: {0}")]
    Constraint(String),
    #[error("stored data is invalid: {0}")]
    Corrupt(String),
    #[error("storage failure: {0}")]
    Storage(String),
    #[error("transaction aborted")]
    Aborted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntryCursor {
    pub name_normalized: String,
    pub entry_id: EntryId,
}

pub trait CatalogRepository {
    fn insert_owner(&self, o: &Owner) -> Result<(), RepoError>;
    fn first_owner(&self) -> Result<Option<Owner>, RepoError>;
    /// The owner's case policy for logical names. `CasePolicy::default()` (insensitive) when unset (O-1).
    fn case_policy(&self, owner: OwnerId) -> Result<CasePolicy, RepoError>;
    /// Records the policy explicitly. Changing it when entries exist needs a key-recomputing migration (not provided).
    fn set_case_policy(
        &self,
        owner: OwnerId,
        policy: CasePolicy,
        now: Millis,
    ) -> Result<(), RepoError>;

    fn insert_folder(&self, f: &Folder) -> Result<(), RepoError>;
    fn update_folder(&self, f: &Folder) -> Result<(), RepoError>;
    fn get_folder(&self, id: FolderId) -> Result<Option<Folder>, RepoError>;
    fn root_folder(&self, owner: OwnerId) -> Result<Option<Folder>, RepoError>;
    fn list_child_folders(&self, parent: FolderId) -> Result<Vec<Folder>, RepoError>;
    fn find_child_folder(
        &self,
        parent: FolderId,
        name_normalized: &str,
    ) -> Result<Option<Folder>, RepoError>;
    /// The chain `folder, parent, ..., root` (includes `folder`).
    fn folder_ancestors(&self, folder: FolderId) -> Result<Vec<FolderId>, RepoError>;

    fn insert_asset(&self, a: &FileAsset) -> Result<(), RepoError>;
    fn update_asset(&self, a: &FileAsset) -> Result<(), RepoError>;
    fn get_asset(&self, id: AssetId) -> Result<Option<FileAsset>, RepoError>;

    fn insert_entry(&self, e: &FileEntry) -> Result<(), RepoError>;
    fn update_entry(&self, e: &FileEntry) -> Result<(), RepoError>;
    fn get_entry(&self, id: EntryId) -> Result<Option<FileEntry>, RepoError>;
    /// Keyset pagination over live entries (never OFFSET).
    fn list_entries(
        &self,
        folder: FolderId,
        after: Option<&EntryCursor>,
        limit: usize,
    ) -> Result<Vec<FileEntry>, RepoError>;
    fn find_live_entry(
        &self,
        folder: FolderId,
        name_normalized: &str,
    ) -> Result<Option<FileEntry>, RepoError>;
    fn entries_for_asset(&self, asset: AssetId) -> Result<Vec<FileEntry>, RepoError>;
}

pub trait StorageRepository {
    fn insert_account(&self, a: &Account) -> Result<(), RepoError>;
    fn insert_provider(&self, p: &StorageProvider) -> Result<(), RepoError>;
    fn update_provider(&self, p: &StorageProvider) -> Result<(), RepoError>;
    fn get_provider(&self, id: ProviderId) -> Result<Option<StorageProvider>, RepoError>;
    fn list_providers(&self) -> Result<Vec<StorageProvider>, RepoError>;

    fn insert_object(&self, o: &StorageObject) -> Result<(), RepoError>;
    fn update_object(&self, o: &StorageObject) -> Result<(), RepoError>;
    fn get_object(&self, id: StorageObjectId) -> Result<Option<StorageObject>, RepoError>;
    fn objects_for_asset(&self, asset: AssetId) -> Result<Vec<StorageObject>, RepoError>;
    fn objects_in_provider(&self, provider: ProviderId) -> Result<Vec<StorageObject>, RepoError>;
    fn find_object_by_marker(&self, marker: &str) -> Result<Option<StorageObject>, RepoError>;
    /// The catalog row for one physical location of one configured provider instance (D-3).
    /// Backed by the unique index on (provider_id, locator): there is at most one.
    fn find_object_by_locator(
        &self,
        provider: ProviderId,
        locator: &ProviderLocator,
    ) -> Result<Option<StorageObject>, RepoError>;
    fn get_source_state(&self, object: StorageObjectId) -> Result<Option<SourceState>, RepoError>;
    /// Inserts or replaces the recorded source fingerprint of an imported object.
    fn put_source_state(&self, s: &SourceState) -> Result<(), RepoError>;
}

pub trait TransferRepository {
    fn insert_job(&self, j: &TransferJob) -> Result<(), RepoError>;
    fn update_job(&self, j: &TransferJob) -> Result<(), RepoError>;
    fn get_job(&self, id: JobId) -> Result<Option<TransferJob>, RepoError>;
    /// The one active job with this idempotency key, if any (unique among active jobs).
    fn active_job_by_key(&self, key: &str) -> Result<Option<TransferJob>, RepoError>;
    fn active_jobs(&self) -> Result<Vec<TransferJob>, RepoError>;
    fn append_job_event(
        &self,
        job: JobId,
        event: &str,
        from_state: &str,
        to_state: &str,
        at: Millis,
    ) -> Result<(), RepoError>;
    fn job_events(&self, job: JobId) -> Result<Vec<(String, String, String)>, RepoError>;
}

pub trait ConflictRepository {
    fn insert_conflict(&self, c: &Conflict) -> Result<(), RepoError>;
    fn open_conflicts(&self) -> Result<Vec<Conflict>, RepoError>;
}

pub trait KeyRepository {
    fn insert_generation(&self, g: &KeyGeneration) -> Result<(), RepoError>;
    fn update_generation_state(&self, id: KeyId, state: KeyGenState) -> Result<(), RepoError>;
    fn list_generations(&self) -> Result<Vec<KeyGeneration>, RepoError>;
    fn insert_chain(&self, c: &ChainEntry) -> Result<(), RepoError>;
    fn list_chain(&self) -> Result<Vec<ChainEntry>, RepoError>;
    /// True when the nonce was unused. `UNIQUE(key_id, nonce)` enforces it (ADR-0010).
    fn claim_wrap_nonce(&self, key: KeyId, nonce: &[u8]) -> Result<bool, RepoError>;
    fn recovery_status(&self) -> Result<RecoveryStatus, RepoError>;
    fn set_recovery_status(&self, s: &RecoveryStatus) -> Result<(), RepoError>;
}

pub trait AuditRepository {
    fn append_audit(
        &self,
        at: Millis,
        action: &str,
        target: &str,
        detail: &str,
    ) -> Result<(), RepoError>;
    fn audit_count(&self) -> Result<u64, RepoError>;
}

pub trait SnapshotRepository {
    fn read_snapshot(&self) -> Result<Snapshot, RepoError>;
    /// Inserts everything. Fails unless the catalog is empty.
    fn restore_snapshot(&self, s: &Snapshot) -> Result<(), RepoError>;
    fn is_empty(&self) -> Result<bool, RepoError>;
}

/// Everything a use case may touch inside one unit of work.
pub trait Repos:
    CatalogRepository
    + StorageRepository
    + TransferRepository
    + ConflictRepository
    + KeyRepository
    + AuditRepository
    + SnapshotRepository
{
}
impl<T> Repos for T where
    T: CatalogRepository
        + StorageRepository
        + TransferRepository
        + ConflictRepository
        + KeyRepository
        + AuditRepository
        + SnapshotRepository
{
}

/// A transactional store. `write` commits when the closure returns `Ok`, and rolls back on `Err`.
pub trait Store: Send + Sync {
    fn read(&self, f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>)
        -> Result<(), RepoError>;
    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError>;
    /// A write transaction for data that can be rebuilt from another source (an import re-reads
    /// the files). The commit need not wait for the disk: after a power loss or an operating
    /// system crash the most recent such commits may be missing, and the next scan restores them.
    /// The catalog is never corrupted by it. The default is an ordinary durable `write`.
    /// Never use it for state that has no other source (transfer jobs, write-ahead intents).
    fn write_rederivable(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.write(f)
    }
}

/// Run a closure in a write transaction and return its value.
pub fn with_write<R, E: From<RepoError>>(
    store: &dyn Store,
    f: impl FnOnce(&dyn Repos) -> Result<R, E>,
) -> Result<R, E> {
    run_write(|g| store.write(g), f)
}
/// `with_write` for rebuildable data (see `Store::write_rederivable`).
pub fn with_write_rederivable<R, E: From<RepoError>>(
    store: &dyn Store,
    f: impl FnOnce(&dyn Repos) -> Result<R, E>,
) -> Result<R, E> {
    run_write(|g| store.write_rederivable(g), f)
}
type TxBody<'a> = &'a mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>;
fn run_write<R, E: From<RepoError>>(
    call: impl FnOnce(TxBody<'_>) -> Result<(), RepoError>,
    f: impl FnOnce(&dyn Repos) -> Result<R, E>,
) -> Result<R, E> {
    let mut f = Some(f);
    let mut out: Option<Result<R, E>> = None;
    let outer = call(&mut |repos| match f.take() {
        Some(f) => match f(repos) {
            Ok(v) => {
                out = Some(Ok(v));
                Ok(())
            }
            Err(e) => {
                out = Some(Err(e));
                Err(RepoError::Aborted)
            }
        },
        None => Err(RepoError::Aborted),
    });
    match out {
        Some(Ok(v)) => outer.map(|_| v).map_err(E::from),
        Some(Err(e)) => Err(e),
        None => Err(E::from(outer.err().unwrap_or(RepoError::Aborted))),
    }
}

/// Run a closure in a read transaction and return its value.
pub fn with_read<R, E: From<RepoError>>(
    store: &dyn Store,
    f: impl FnOnce(&dyn Repos) -> Result<R, E>,
) -> Result<R, E> {
    let mut f = Some(f);
    let mut out: Option<Result<R, E>> = None;
    let outer = store.read(&mut |repos| match f.take() {
        Some(f) => match f(repos) {
            Ok(v) => {
                out = Some(Ok(v));
                Ok(())
            }
            Err(e) => {
                out = Some(Err(e));
                Err(RepoError::Aborted)
            }
        },
        None => Err(RepoError::Aborted),
    });
    match out {
        Some(Ok(v)) => outer.map(|_| v).map_err(E::from),
        Some(Err(e)) => Err(e),
        None => Err(E::from(outer.err().unwrap_or(RepoError::Aborted))),
    }
}
