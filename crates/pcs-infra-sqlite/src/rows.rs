//! Row mapping and repository implementations over one SQLite connection or transaction.
use pcs_domain::catalog::{FileAsset, FileEntry, Folder, Owner};
use pcs_domain::conflict::Conflict;
use pcs_domain::enums::*;
use pcs_domain::security::{ChainEntry, KeyGeneration, RecoveryStatus};
use pcs_domain::snapshot::Snapshot;
use pcs_domain::storage::{
    Account, EncryptionMeta, ProviderLocator, SourceFingerprint, SourceState, StorageObject,
    StorageProvider,
};
use pcs_domain::transfer::{Lease, TransferJob};
use pcs_domain::*;
use pcs_ports::*;
use rusqlite::types::Type;
use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row};

pub(crate) fn map_err(e: rusqlite::Error) -> RepoError {
    if let rusqlite::Error::SqliteFailure(err, msg) = &e {
        if err.code == ErrorCode::ConstraintViolation {
            let m = msg.clone().unwrap_or_else(|| e.to_string());
            // 2067 = SQLITE_CONSTRAINT_UNIQUE, 1555 = SQLITE_CONSTRAINT_PRIMARYKEY
            return if matches!(err.extended_code.get(), 2067 | 1555) {
                RepoError::Duplicate(m)
            } else {
                RepoError::Constraint(m)
            };
        }
    }
    RepoError::Storage(e.to_string())
}

fn conv(i: usize, t: Type, m: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(i, t, m.to_string().into())
}
fn id16(r: &Row, i: usize) -> rusqlite::Result<[u8; 16]> {
    let v: Vec<u8> = r.get(i)?;
    v.try_into()
        .map_err(|_| conv(i, Type::Blob, "id must be 16 bytes"))
}
fn opt_id16(r: &Row, i: usize) -> rusqlite::Result<Option<[u8; 16]>> {
    let v: Option<Vec<u8>> = r.get(i)?;
    v.map(|v| {
        v.try_into()
            .map_err(|_| conv(i, Type::Blob, "id must be 16 bytes"))
    })
    .transpose()
}
fn digest(r: &Row, i: usize) -> rusqlite::Result<Sha256Digest> {
    let v: Vec<u8> = r.get(i)?;
    Sha256Digest::from_slice(&v).map_err(|_| conv(i, Type::Blob, "hash must be 32 bytes"))
}
fn opt_digest(r: &Row, i: usize) -> rusqlite::Result<Option<Sha256Digest>> {
    let v: Option<Vec<u8>> = r.get(i)?;
    v.map(|v| {
        Sha256Digest::from_slice(&v).map_err(|_| conv(i, Type::Blob, "hash must be 32 bytes"))
    })
    .transpose()
}
fn en<T>(r: &Row, i: usize, parse: fn(&str) -> Result<T, DomainError>) -> rusqlite::Result<T> {
    let s: String = r.get(i)?;
    parse(&s).map_err(|e| rusqlite::Error::FromSqlConversionFailure(i, Type::Text, Box::new(e)))
}
fn hash_blob(h: &Option<Sha256Digest>) -> Option<Vec<u8>> {
    h.map(|d| d.0.to_vec())
}
fn uint(r: &Row, i: usize) -> rusqlite::Result<u64> {
    let v: i64 = r.get(i)?;
    u64::try_from(v).map_err(|_| conv(i, Type::Integer, "negative value"))
}
fn i64_of(v: u64) -> Result<i64, RepoError> {
    i64::try_from(v).map_err(|_| RepoError::Constraint("value exceeds i64".into()))
}

pub(crate) struct SqliteRepos<'a> {
    conn: &'a Connection,
}
impl<'a> SqliteRepos<'a> {
    pub(crate) fn new(conn: &'a Connection) -> Self {
        Self { conn }
    }
}

fn owner_from(r: &Row) -> rusqlite::Result<Owner> {
    Ok(Owner {
        owner_id: OwnerId::from_bytes(id16(r, 0)?),
        display_name: r.get(1)?,
        created_at: r.get(2)?,
        updated_at: r.get(3)?,
        revision: uint(r, 4)?,
    })
}
const FOLDER_COLS: &str = "folder_id, owner_id, parent_folder_id, name, name_normalized, created_at, updated_at, deleted_at, revision";
fn folder_from(r: &Row) -> rusqlite::Result<Folder> {
    Ok(Folder {
        folder_id: FolderId::from_bytes(id16(r, 0)?),
        owner_id: OwnerId::from_bytes(id16(r, 1)?),
        parent_folder_id: opt_id16(r, 2)?.map(FolderId::from_bytes),
        name: r.get(3)?,
        name_normalized: r.get(4)?,
        created_at: r.get(5)?,
        updated_at: r.get(6)?,
        deleted_at: r.get(7)?,
        revision: uint(r, 8)?,
    })
}
const ASSET_COLS: &str = "asset_id, owner_id, original_name, extension, mime_type, size_bytes, plaintext_hash, version, status, created_at, updated_at, deleted_at, revision";
fn asset_from(r: &Row) -> rusqlite::Result<FileAsset> {
    Ok(FileAsset {
        asset_id: AssetId::from_bytes(id16(r, 0)?),
        owner_id: OwnerId::from_bytes(id16(r, 1)?),
        original_name: r.get(2)?,
        extension: r.get(3)?,
        mime_type: r.get(4)?,
        size_bytes: uint(r, 5)?,
        plaintext_hash: opt_digest(r, 6)?,
        version: r.get(7)?,
        status: en(r, 8, AssetStatus::parse)?,
        created_at: r.get(9)?,
        updated_at: r.get(10)?,
        deleted_at: r.get(11)?,
        revision: uint(r, 12)?,
    })
}
const ENTRY_COLS: &str = "entry_id, owner_id, asset_id, parent_folder_id, name, name_normalized, entry_kind, status, created_at, updated_at, deleted_at, revision";
fn entry_from(r: &Row) -> rusqlite::Result<FileEntry> {
    Ok(FileEntry {
        entry_id: EntryId::from_bytes(id16(r, 0)?),
        owner_id: OwnerId::from_bytes(id16(r, 1)?),
        asset_id: AssetId::from_bytes(id16(r, 2)?),
        parent_folder_id: FolderId::from_bytes(id16(r, 3)?),
        name: r.get(4)?,
        name_normalized: r.get(5)?,
        kind: en(r, 6, EntryKind::parse)?,
        status: en(r, 7, EntryStatus::parse)?,
        created_at: r.get(8)?,
        updated_at: r.get(9)?,
        deleted_at: r.get(10)?,
        revision: uint(r, 11)?,
    })
}
const ACCOUNT_COLS: &str = "account_id, owner_id, provider_type, external_ref, display_name, status, created_at, updated_at, revision";
fn account_from(r: &Row) -> rusqlite::Result<Account> {
    Ok(Account {
        account_id: AccountId::from_bytes(id16(r, 0)?),
        owner_id: OwnerId::from_bytes(id16(r, 1)?),
        provider_type: en(r, 2, ProviderType::parse)?,
        external_ref: r.get(3)?,
        display_name: r.get(4)?,
        status: en(r, 5, AccountStatus::parse)?,
        created_at: r.get(6)?,
        updated_at: r.get(7)?,
        revision: uint(r, 8)?,
    })
}
const PROVIDER_COLS: &str = "provider_id, account_id, provider_type, display_name, connection_status, configuration_ref, encryption_policy, created_at, updated_at, revision";
fn provider_from(r: &Row) -> rusqlite::Result<StorageProvider> {
    Ok(StorageProvider {
        provider_id: ProviderId::from_bytes(id16(r, 0)?),
        account_id: AccountId::from_bytes(id16(r, 1)?),
        provider_type: en(r, 2, ProviderType::parse)?,
        display_name: r.get(3)?,
        connection_status: en(r, 4, ConnectionStatus::parse)?,
        configuration_ref: r.get(5)?,
        encryption_policy: en(r, 6, EncryptionPolicy::parse)?,
        created_at: r.get(7)?,
        updated_at: r.get(8)?,
        revision: uint(r, 9)?,
    })
}
const OBJECT_COLS: &str = "storage_object_id, asset_id, asset_version, provider_id, locator, locator_version, layout, size_bytes, plaintext_hash, payload_hash, encryption_mode, key_id, scheme_version, envelope_version, wrap_nonce, wrapped_dek, intent_marker, state, verification, verified_at, created_at, updated_at, revision, trash_ref";
fn object_from(r: &Row) -> rusqlite::Result<StorageObject> {
    let key_id = opt_id16(r, 11)?.map(KeyId::from_bytes);
    let encryption = match key_id {
        Some(key_id) => Some(EncryptionMeta {
            key_id,
            scheme_version: r.get(12)?,
            envelope_version: r.get(13)?,
            wrap_nonce: r.get(14)?,
            wrapped_dek: r.get(15)?,
        }),
        None => None,
    };
    let locator: Option<Vec<u8>> = r.get(4)?;
    Ok(StorageObject {
        storage_object_id: StorageObjectId::from_bytes(id16(r, 0)?),
        asset_id: AssetId::from_bytes(id16(r, 1)?),
        asset_version: r.get(2)?,
        provider_id: ProviderId::from_bytes(id16(r, 3)?),
        locator: locator.map(ProviderLocator),
        locator_version: r.get(5)?,
        layout: en(r, 6, Layout::parse)?,
        size_bytes: uint(r, 7)?,
        plaintext_hash: digest(r, 8)?,
        payload_hash: opt_digest(r, 9)?,
        encryption_mode: en(r, 10, EncryptionMode::parse)?,
        encryption,
        intent_marker: r.get(16)?,
        state: en(r, 17, ObjectState::parse)?,
        trash_ref: r.get(23)?,
        verification: en(r, 18, Verification::parse)?,
        verified_at: r.get(19)?,
        created_at: r.get(20)?,
        updated_at: r.get(21)?,
        revision: uint(r, 22)?,
    })
}
const JOB_COLS: &str = "job_id, asset_id, asset_version, operation, source_object_id, destination_provider_id, target_object_id, target_path, idempotency_key, retry_of, lifecycle, phase, exec_state, suspend_reasons, failure_class, error_code, attempt, max_attempts, next_attempt_at, remote_outcome, reconciliation, priority, progress_bytes, total_bytes, lease_id, lease_expires_at, created_at, updated_at";
fn job_from(r: &Row) -> rusqlite::Result<TransferJob> {
    let lease_id: Option<String> = r.get(24)?;
    let lease_exp: Option<i64> = r.get(25)?;
    Ok(TransferJob {
        job_id: JobId::from_bytes(id16(r, 0)?),
        asset_id: AssetId::from_bytes(id16(r, 1)?),
        asset_version: r.get(2)?,
        operation: en(r, 3, Operation::parse)?,
        source_object_id: opt_id16(r, 4)?.map(StorageObjectId::from_bytes),
        destination_provider_id: opt_id16(r, 5)?.map(ProviderId::from_bytes),
        target_object_id: opt_id16(r, 6)?.map(StorageObjectId::from_bytes),
        target_path: r.get(7)?,
        idempotency_key: r.get(8)?,
        retry_of: opt_id16(r, 9)?.map(JobId::from_bytes),
        lifecycle: en(r, 10, Lifecycle::parse)?,
        phase: en(r, 11, Phase::parse)?,
        exec: en(r, 12, Exec::parse)?,
        suspend_reasons: r.get(13)?,
        failure: en(r, 14, FailureClass::parse)?,
        error_code: r.get(15)?,
        attempt: r.get(16)?,
        max_attempts: r.get(17)?,
        next_attempt_at: r.get(18)?,
        remote_outcome: en(r, 19, RemoteOutcome::parse)?,
        reconciliation: en(r, 20, Reconciliation::parse)?,
        priority: r.get(21)?,
        progress_bytes: uint(r, 22)?,
        total_bytes: uint(r, 23)?,
        lease: match (lease_id, lease_exp) {
            (Some(id), Some(expires_at)) => Some(Lease { id, expires_at }),
            _ => None,
        },
        created_at: r.get(26)?,
        updated_at: r.get(27)?,
    })
}
fn conflict_from(r: &Row) -> rusqlite::Result<Conflict> {
    Ok(Conflict {
        conflict_id: ConflictId::from_bytes(id16(r, 0)?),
        asset_id: opt_id16(r, 1)?.map(AssetId::from_bytes),
        storage_object_id: opt_id16(r, 2)?.map(StorageObjectId::from_bytes),
        provider_id: opt_id16(r, 3)?.map(ProviderId::from_bytes),
        kind: en(r, 4, ConflictKind::parse)?,
        state: en(r, 5, ConflictState::parse)?,
        detected_at: r.get(6)?,
        resolved_at: r.get(7)?,
        details: r.get(8)?,
    })
}

fn b(id: [u8; 16]) -> Vec<u8> {
    id.to_vec()
}

impl SqliteRepos<'_> {
    fn one<T>(
        &self,
        sql: &str,
        p: impl rusqlite::Params,
        f: fn(&Row) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, RepoError> {
        self.conn.query_row(sql, p, f).optional().map_err(map_err)
    }
    fn many<T>(
        &self,
        sql: &str,
        p: impl rusqlite::Params,
        f: fn(&Row) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, RepoError> {
        let mut st = self.conn.prepare_cached(sql).map_err(map_err)?;
        let rows = st.query_map(p, f).map_err(map_err)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(map_err)
    }
    fn exec(&self, sql: &str, p: impl rusqlite::Params) -> Result<usize, RepoError> {
        self.conn.execute(sql, p).map_err(map_err)
    }
    fn expect_one(n: usize, what: &'static str) -> Result<(), RepoError> {
        if n == 1 {
            Ok(())
        } else {
            Err(RepoError::NotFound(what))
        }
    }
}

impl CatalogRepository for SqliteRepos<'_> {
    fn insert_owner(&self, o: &Owner) -> Result<(), RepoError> {
        self.exec("INSERT INTO owners(owner_id, display_name, created_at, updated_at, revision) VALUES (?1,?2,?3,?4,?5)", params![b(o.owner_id.as_bytes()), o.display_name, o.created_at, o.updated_at, i64_of(o.revision)?])?;
        Ok(())
    }
    fn first_owner(&self) -> Result<Option<Owner>, RepoError> {
        self.one("SELECT owner_id, display_name, created_at, updated_at, revision FROM owners ORDER BY created_at, owner_id LIMIT 1", [], owner_from)
    }
    fn case_policy(&self, owner: OwnerId) -> Result<CasePolicy, RepoError> {
        let p = self.one(
            "SELECT case_policy FROM owner_settings WHERE owner_id=?1",
            params![b(owner.as_bytes())],
            |r| en(r, 0, CasePolicy::parse),
        )?;
        Ok(p.unwrap_or_default())
    }
    fn set_case_policy(
        &self,
        owner: OwnerId,
        policy: CasePolicy,
        now: Millis,
    ) -> Result<(), RepoError> {
        self.exec(
            "INSERT INTO owner_settings(owner_id, case_policy, updated_at) VALUES (?1,?2,?3) ON CONFLICT(owner_id) DO UPDATE SET case_policy=excluded.case_policy, updated_at=excluded.updated_at",
            params![b(owner.as_bytes()), policy.as_str(), now],
        )?;
        Ok(())
    }

    fn insert_folder(&self, f: &Folder) -> Result<(), RepoError> {
        self.exec(
            &format!("INSERT INTO folders({FOLDER_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)"),
            params![
                b(f.folder_id.as_bytes()),
                b(f.owner_id.as_bytes()),
                f.parent_folder_id.map(|p| b(p.as_bytes())),
                f.name,
                f.name_normalized,
                f.created_at,
                f.updated_at,
                f.deleted_at,
                i64_of(f.revision)?
            ],
        )?;
        Ok(())
    }
    fn update_folder(&self, f: &Folder) -> Result<(), RepoError> {
        let n = self.exec("UPDATE folders SET parent_folder_id=?2, name=?3, name_normalized=?4, updated_at=?5, deleted_at=?6, revision=?7 WHERE folder_id=?1", params![b(f.folder_id.as_bytes()), f.parent_folder_id.map(|p| b(p.as_bytes())), f.name, f.name_normalized, f.updated_at, f.deleted_at, i64_of(f.revision)?])?;
        Self::expect_one(n, "folder")
    }
    fn get_folder(&self, id: FolderId) -> Result<Option<Folder>, RepoError> {
        self.one(
            &format!("SELECT {FOLDER_COLS} FROM folders WHERE folder_id=?1"),
            params![b(id.as_bytes())],
            folder_from,
        )
    }
    fn root_folder(&self, owner: OwnerId) -> Result<Option<Folder>, RepoError> {
        self.one(
            &format!(
                "SELECT {FOLDER_COLS} FROM folders WHERE owner_id=?1 AND parent_folder_id IS NULL"
            ),
            params![b(owner.as_bytes())],
            folder_from,
        )
    }
    fn list_child_folders(&self, parent: FolderId) -> Result<Vec<Folder>, RepoError> {
        self.many(&format!("SELECT {FOLDER_COLS} FROM folders WHERE parent_folder_id=?1 AND deleted_at IS NULL ORDER BY name_normalized, folder_id"), params![b(parent.as_bytes())], folder_from)
    }
    fn find_child_folder(
        &self,
        parent: FolderId,
        name_normalized: &str,
    ) -> Result<Option<Folder>, RepoError> {
        self.one(&format!("SELECT {FOLDER_COLS} FROM folders WHERE parent_folder_id=?1 AND name_normalized=?2 AND deleted_at IS NULL"), params![b(parent.as_bytes()), name_normalized], folder_from)
    }
    fn folder_ancestors(&self, folder: FolderId) -> Result<Vec<FolderId>, RepoError> {
        let mut out = vec![];
        let mut cur = Some(folder);
        while let Some(id) = cur {
            if out.contains(&id) {
                return Err(RepoError::Corrupt("folder cycle in catalog".into()));
            }
            let f = self.get_folder(id)?.ok_or(RepoError::NotFound("folder"))?;
            out.push(id);
            cur = f.parent_folder_id;
        }
        Ok(out)
    }

    fn insert_asset(&self, a: &FileAsset) -> Result<(), RepoError> {
        self.exec(&format!("INSERT INTO file_assets({ASSET_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)"), params![b(a.asset_id.as_bytes()), b(a.owner_id.as_bytes()), a.original_name, a.extension, a.mime_type, i64_of(a.size_bytes)?, hash_blob(&a.plaintext_hash), a.version, a.status.as_str(), a.created_at, a.updated_at, a.deleted_at, i64_of(a.revision)?])?;
        Ok(())
    }
    fn update_asset(&self, a: &FileAsset) -> Result<(), RepoError> {
        let n = self.exec("UPDATE file_assets SET size_bytes=?2, plaintext_hash=?3, version=?4, status=?5, updated_at=?6, deleted_at=?7, revision=?8 WHERE asset_id=?1", params![b(a.asset_id.as_bytes()), i64_of(a.size_bytes)?, hash_blob(&a.plaintext_hash), a.version, a.status.as_str(), a.updated_at, a.deleted_at, i64_of(a.revision)?])?;
        Self::expect_one(n, "asset")
    }
    fn get_asset(&self, id: AssetId) -> Result<Option<FileAsset>, RepoError> {
        self.one(
            &format!("SELECT {ASSET_COLS} FROM file_assets WHERE asset_id=?1"),
            params![b(id.as_bytes())],
            asset_from,
        )
    }

    fn insert_entry(&self, e: &FileEntry) -> Result<(), RepoError> {
        self.exec(&format!("INSERT INTO file_entries({ENTRY_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)"), params![b(e.entry_id.as_bytes()), b(e.owner_id.as_bytes()), b(e.asset_id.as_bytes()), b(e.parent_folder_id.as_bytes()), e.name, e.name_normalized, e.kind.as_str(), e.status.as_str(), e.created_at, e.updated_at, e.deleted_at, i64_of(e.revision)?])?;
        Ok(())
    }
    fn update_entry(&self, e: &FileEntry) -> Result<(), RepoError> {
        let n = self.exec("UPDATE file_entries SET parent_folder_id=?2, name=?3, name_normalized=?4, status=?5, updated_at=?6, deleted_at=?7, revision=?8 WHERE entry_id=?1", params![b(e.entry_id.as_bytes()), b(e.parent_folder_id.as_bytes()), e.name, e.name_normalized, e.status.as_str(), e.updated_at, e.deleted_at, i64_of(e.revision)?])?;
        Self::expect_one(n, "entry")
    }
    fn get_entry(&self, id: EntryId) -> Result<Option<FileEntry>, RepoError> {
        self.one(
            &format!("SELECT {ENTRY_COLS} FROM file_entries WHERE entry_id=?1"),
            params![b(id.as_bytes())],
            entry_from,
        )
    }
    fn list_entries(
        &self,
        folder: FolderId,
        after: Option<&EntryCursor>,
        limit: usize,
    ) -> Result<Vec<FileEntry>, RepoError> {
        let (name, id) = match after {
            Some(c) => (c.name_normalized.clone(), b(c.entry_id.as_bytes())),
            None => (String::new(), vec![0u8; 16]),
        };
        self.many(&format!("SELECT {ENTRY_COLS} FROM file_entries WHERE parent_folder_id=?1 AND status='ACTIVE' AND (name_normalized, entry_id) > (?2, ?3) ORDER BY name_normalized, entry_id LIMIT ?4"), params![b(folder.as_bytes()), name, id, i64::try_from(limit).unwrap_or(i64::MAX)], entry_from)
    }
    fn find_live_entry(
        &self,
        folder: FolderId,
        name_normalized: &str,
    ) -> Result<Option<FileEntry>, RepoError> {
        self.one(&format!("SELECT {ENTRY_COLS} FROM file_entries WHERE parent_folder_id=?1 AND name_normalized=?2 AND status='ACTIVE'"), params![b(folder.as_bytes()), name_normalized], entry_from)
    }
    fn entries_for_asset(&self, asset: AssetId) -> Result<Vec<FileEntry>, RepoError> {
        self.many(&format!("SELECT {ENTRY_COLS} FROM file_entries WHERE asset_id=?1 ORDER BY created_at, entry_id"), params![b(asset.as_bytes())], entry_from)
    }
}

impl StorageRepository for SqliteRepos<'_> {
    fn insert_account(&self, a: &Account) -> Result<(), RepoError> {
        self.exec(
            &format!("INSERT INTO accounts({ACCOUNT_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)"),
            params![
                b(a.account_id.as_bytes()),
                b(a.owner_id.as_bytes()),
                a.provider_type.as_str(),
                a.external_ref,
                a.display_name,
                a.status.as_str(),
                a.created_at,
                a.updated_at,
                i64_of(a.revision)?
            ],
        )?;
        Ok(())
    }
    fn insert_provider(&self, p: &StorageProvider) -> Result<(), RepoError> {
        self.exec(&format!("INSERT INTO storage_providers({PROVIDER_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)"), params![b(p.provider_id.as_bytes()), b(p.account_id.as_bytes()), p.provider_type.as_str(), p.display_name, p.connection_status.as_str(), p.configuration_ref, p.encryption_policy.as_str(), p.created_at, p.updated_at, i64_of(p.revision)?])?;
        Ok(())
    }
    fn update_provider(&self, p: &StorageProvider) -> Result<(), RepoError> {
        let n = self.exec("UPDATE storage_providers SET display_name=?2, connection_status=?3, configuration_ref=?4, encryption_policy=?5, updated_at=?6, revision=?7 WHERE provider_id=?1", params![b(p.provider_id.as_bytes()), p.display_name, p.connection_status.as_str(), p.configuration_ref, p.encryption_policy.as_str(), p.updated_at, i64_of(p.revision)?])?;
        Self::expect_one(n, "provider")
    }
    fn get_provider(&self, id: ProviderId) -> Result<Option<StorageProvider>, RepoError> {
        self.one(
            &format!("SELECT {PROVIDER_COLS} FROM storage_providers WHERE provider_id=?1"),
            params![b(id.as_bytes())],
            provider_from,
        )
    }
    fn list_providers(&self) -> Result<Vec<StorageProvider>, RepoError> {
        self.many(
            &format!(
                "SELECT {PROVIDER_COLS} FROM storage_providers ORDER BY created_at, provider_id"
            ),
            [],
            provider_from,
        )
    }

    fn insert_object(&self, o: &StorageObject) -> Result<(), RepoError> {
        let e = o.encryption.as_ref();
        self.exec(&format!("INSERT INTO storage_objects({OBJECT_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)"), params![
            b(o.storage_object_id.as_bytes()), b(o.asset_id.as_bytes()), o.asset_version, b(o.provider_id.as_bytes()), o.locator.as_ref().map(|l| l.0.clone()), o.locator_version, o.layout.as_str(), i64_of(o.size_bytes)?,
            o.plaintext_hash.0.to_vec(), hash_blob(&o.payload_hash), o.encryption_mode.as_str(), e.map(|e| b(e.key_id.as_bytes())), e.map(|e| e.scheme_version), e.map(|e| e.envelope_version), e.map(|e| e.wrap_nonce.clone()), e.map(|e| e.wrapped_dek.clone()),
            o.intent_marker, o.state.as_str(), o.verification.as_str(), o.verified_at, o.created_at, o.updated_at, i64_of(o.revision)?, o.trash_ref])?;
        Ok(())
    }
    fn update_object(&self, o: &StorageObject) -> Result<(), RepoError> {
        let e = o.encryption.as_ref();
        let n = self.exec("UPDATE storage_objects SET locator=?2, size_bytes=?3, payload_hash=?4, encryption_mode=?5, key_id=?6, scheme_version=?7, envelope_version=?8, wrap_nonce=?9, wrapped_dek=?10, state=?11, verification=?12, verified_at=?13, updated_at=?14, revision=?15, trash_ref=?16 WHERE storage_object_id=?1", params![
            b(o.storage_object_id.as_bytes()), o.locator.as_ref().map(|l| l.0.clone()), i64_of(o.size_bytes)?, hash_blob(&o.payload_hash), o.encryption_mode.as_str(), e.map(|e| b(e.key_id.as_bytes())), e.map(|e| e.scheme_version), e.map(|e| e.envelope_version), e.map(|e| e.wrap_nonce.clone()), e.map(|e| e.wrapped_dek.clone()),
            o.state.as_str(), o.verification.as_str(), o.verified_at, o.updated_at, i64_of(o.revision)?, o.trash_ref])?;
        Self::expect_one(n, "storage object")
    }
    fn get_object(&self, id: StorageObjectId) -> Result<Option<StorageObject>, RepoError> {
        self.one(
            &format!("SELECT {OBJECT_COLS} FROM storage_objects WHERE storage_object_id=?1"),
            params![b(id.as_bytes())],
            object_from,
        )
    }
    fn objects_for_asset(&self, asset: AssetId) -> Result<Vec<StorageObject>, RepoError> {
        self.many(&format!("SELECT {OBJECT_COLS} FROM storage_objects WHERE asset_id=?1 ORDER BY created_at, storage_object_id"), params![b(asset.as_bytes())], object_from)
    }
    fn objects_in_provider(&self, provider: ProviderId) -> Result<Vec<StorageObject>, RepoError> {
        self.many(&format!("SELECT {OBJECT_COLS} FROM storage_objects WHERE provider_id=?1 ORDER BY created_at, storage_object_id"), params![b(provider.as_bytes())], object_from)
    }
    fn find_object_by_marker(&self, marker: &str) -> Result<Option<StorageObject>, RepoError> {
        self.one(
            &format!("SELECT {OBJECT_COLS} FROM storage_objects WHERE intent_marker=?1"),
            params![marker],
            object_from,
        )
    }
    fn find_object_by_locator(
        &self,
        provider: ProviderId,
        locator: &ProviderLocator,
    ) -> Result<Option<StorageObject>, RepoError> {
        // Same predicate as the partial unique index ux_obj_provider_locator.
        self.one(
            &format!("SELECT {OBJECT_COLS} FROM storage_objects WHERE provider_id=?1 AND locator=?2 AND locator IS NOT NULL"),
            params![b(provider.as_bytes()), locator.0.clone()],
            object_from,
        )
    }
    fn get_source_state(&self, object: StorageObjectId) -> Result<Option<SourceState>, RepoError> {
        self.one(
            "SELECT storage_object_id, size_bytes, modified_ns, identity, observed_at FROM source_fingerprints WHERE storage_object_id=?1",
            params![b(object.as_bytes())],
            |r| {
                Ok(SourceState {
                    storage_object_id: StorageObjectId::from_bytes(id16(r, 0)?),
                    fingerprint: SourceFingerprint {
                        size: uint(r, 1)?,
                        modified_ns: r.get(2)?,
                        identity: r.get(3)?,
                    },
                    observed_at: r.get(4)?,
                })
            },
        )
    }
    fn put_source_state(&self, s: &SourceState) -> Result<(), RepoError> {
        self.exec(
            "INSERT INTO source_fingerprints(storage_object_id, size_bytes, modified_ns, identity, observed_at) VALUES (?1,?2,?3,?4,?5) ON CONFLICT(storage_object_id) DO UPDATE SET size_bytes=excluded.size_bytes, modified_ns=excluded.modified_ns, identity=excluded.identity, observed_at=excluded.observed_at",
            params![
                b(s.storage_object_id.as_bytes()),
                i64_of(s.fingerprint.size)?,
                s.fingerprint.modified_ns,
                s.fingerprint.identity,
                s.observed_at
            ],
        )?;
        Ok(())
    }
}

fn job_params(j: &TransferJob) -> Result<Vec<rusqlite::types::Value>, RepoError> {
    use rusqlite::types::Value as V;
    let opt = |o: Option<[u8; 16]>| o.map(|x| V::Blob(x.to_vec())).unwrap_or(V::Null);
    let ost = |o: Option<String>| o.map(V::Text).unwrap_or(V::Null);
    Ok(vec![
        V::Blob(j.job_id.as_bytes().to_vec()),
        V::Blob(j.asset_id.as_bytes().to_vec()),
        V::Integer(j.asset_version.into()),
        V::Text(j.operation.as_str().into()),
        opt(j.source_object_id.map(|x| x.as_bytes())),
        opt(j.destination_provider_id.map(|x| x.as_bytes())),
        opt(j.target_object_id.map(|x| x.as_bytes())),
        ost(j.target_path.clone()),
        V::Text(j.idempotency_key.clone()),
        opt(j.retry_of.map(|x| x.as_bytes())),
        V::Text(j.lifecycle.as_str().into()),
        V::Text(j.phase.as_str().into()),
        V::Text(j.exec.as_str().into()),
        V::Integer(j.suspend_reasons.into()),
        V::Text(j.failure.as_str().into()),
        ost(j.error_code.clone()),
        V::Integer(j.attempt.into()),
        V::Integer(j.max_attempts.into()),
        j.next_attempt_at.map(V::Integer).unwrap_or(V::Null),
        V::Text(j.remote_outcome.as_str().into()),
        V::Text(j.reconciliation.as_str().into()),
        V::Integer(j.priority.into()),
        V::Integer(i64_of(j.progress_bytes)?),
        V::Integer(i64_of(j.total_bytes)?),
        ost(j.lease.as_ref().map(|l| l.id.clone())),
        j.lease
            .as_ref()
            .map(|l| V::Integer(l.expires_at))
            .unwrap_or(V::Null),
        V::Integer(j.created_at),
        V::Integer(j.updated_at),
    ])
}

impl TransferRepository for SqliteRepos<'_> {
    fn insert_job(&self, j: &TransferJob) -> Result<(), RepoError> {
        let ph = (1..=28)
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(",");
        self.exec(
            &format!("INSERT INTO transfer_jobs({JOB_COLS}) VALUES ({ph})"),
            rusqlite::params_from_iter(job_params(j)?),
        )?;
        Ok(())
    }
    fn update_job(&self, j: &TransferJob) -> Result<(), RepoError> {
        let n = self.exec("UPDATE transfer_jobs SET lifecycle=?11, phase=?12, exec_state=?13, suspend_reasons=?14, failure_class=?15, error_code=?16, attempt=?17, max_attempts=?18, next_attempt_at=?19, remote_outcome=?20, reconciliation=?21, priority=?22, progress_bytes=?23, total_bytes=?24, lease_id=?25, lease_expires_at=?26, target_object_id=?7, updated_at=?28 WHERE job_id=?1", rusqlite::params_from_iter(job_params(j)?))?;
        Self::expect_one(n, "job")
    }
    fn get_job(&self, id: JobId) -> Result<Option<TransferJob>, RepoError> {
        self.one(
            &format!("SELECT {JOB_COLS} FROM transfer_jobs WHERE job_id=?1"),
            params![b(id.as_bytes())],
            job_from,
        )
    }
    fn active_job_by_key(&self, key: &str) -> Result<Option<TransferJob>, RepoError> {
        self.one(&format!("SELECT {JOB_COLS} FROM transfer_jobs WHERE idempotency_key=?1 AND lifecycle='ACTIVE'"), params![key], job_from)
    }
    fn active_jobs(&self) -> Result<Vec<TransferJob>, RepoError> {
        self.many(&format!("SELECT {JOB_COLS} FROM transfer_jobs WHERE lifecycle='ACTIVE' ORDER BY priority DESC, created_at, job_id"), [], job_from)
    }
    fn append_job_event(
        &self,
        job: JobId,
        event: &str,
        from_state: &str,
        to_state: &str,
        at: Millis,
    ) -> Result<(), RepoError> {
        self.exec("INSERT INTO transfer_events(job_id, event, from_state, to_state, at) VALUES (?1,?2,?3,?4,?5)", params![b(job.as_bytes()), event, from_state, to_state, at])?;
        Ok(())
    }
    fn job_events(&self, job: JobId) -> Result<Vec<(String, String, String)>, RepoError> {
        self.many(
            "SELECT event, from_state, to_state FROM transfer_events WHERE job_id=?1 ORDER BY seq",
            params![b(job.as_bytes())],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
    }
}

impl ConflictRepository for SqliteRepos<'_> {
    fn insert_conflict(&self, c: &Conflict) -> Result<(), RepoError> {
        self.exec("INSERT INTO conflicts(conflict_id, asset_id, storage_object_id, provider_id, kind, state, detected_at, resolved_at, details) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)", params![b(c.conflict_id.as_bytes()), c.asset_id.map(|x| b(x.as_bytes())), c.storage_object_id.map(|x| b(x.as_bytes())), c.provider_id.map(|x| b(x.as_bytes())), c.kind.as_str(), c.state.as_str(), c.detected_at, c.resolved_at, c.details])?;
        Ok(())
    }
    fn open_conflicts(&self) -> Result<Vec<Conflict>, RepoError> {
        self.many("SELECT conflict_id, asset_id, storage_object_id, provider_id, kind, state, detected_at, resolved_at, details FROM conflicts WHERE state='OPEN' ORDER BY detected_at, conflict_id", [], conflict_from)
    }
}

fn keygen_from(r: &Row) -> rusqlite::Result<KeyGeneration> {
    let fp: Vec<u8> = r.get(2)?;
    Ok(KeyGeneration {
        key_id: KeyId::from_bytes(id16(r, 0)?),
        scheme_version: r.get(1)?,
        fingerprint: fp
            .try_into()
            .map_err(|_| conv(2, Type::Blob, "fingerprint must be 8 bytes"))?,
        state: en(r, 3, KeyGenState::parse)?,
        created_at: r.get(4)?,
    })
}
fn chain_from(r: &Row) -> rusqlite::Result<ChainEntry> {
    Ok(ChainEntry {
        old_key_id: KeyId::from_bytes(id16(r, 0)?),
        new_key_id: KeyId::from_bytes(id16(r, 1)?),
        nonce: r.get(2)?,
        wrapped_old_kek: r.get(3)?,
        created_at: r.get(4)?,
    })
}

impl KeyRepository for SqliteRepos<'_> {
    fn insert_generation(&self, g: &KeyGeneration) -> Result<(), RepoError> {
        self.exec("INSERT INTO key_generations(key_id, scheme_version, fingerprint, state, created_at) VALUES (?1,?2,?3,?4,?5)", params![b(g.key_id.as_bytes()), g.scheme_version, g.fingerprint.to_vec(), g.state.as_str(), g.created_at])?;
        Ok(())
    }
    fn update_generation_state(&self, id: KeyId, state: KeyGenState) -> Result<(), RepoError> {
        let n = self.exec(
            "UPDATE key_generations SET state=?2 WHERE key_id=?1",
            params![b(id.as_bytes()), state.as_str()],
        )?;
        Self::expect_one(n, "key generation")
    }
    fn list_generations(&self) -> Result<Vec<KeyGeneration>, RepoError> {
        self.many("SELECT key_id, scheme_version, fingerprint, state, created_at FROM key_generations ORDER BY created_at, key_id", [], keygen_from)
    }
    fn insert_chain(&self, c: &ChainEntry) -> Result<(), RepoError> {
        self.exec("INSERT INTO key_chain(old_key_id, new_key_id, nonce, wrapped_old_kek, created_at) VALUES (?1,?2,?3,?4,?5)", params![b(c.old_key_id.as_bytes()), b(c.new_key_id.as_bytes()), c.nonce, c.wrapped_old_kek, c.created_at])?;
        Ok(())
    }
    fn list_chain(&self) -> Result<Vec<ChainEntry>, RepoError> {
        self.many("SELECT old_key_id, new_key_id, nonce, wrapped_old_kek, created_at FROM key_chain ORDER BY created_at, old_key_id", [], chain_from)
    }
    fn claim_wrap_nonce(&self, key: KeyId, nonce: &[u8]) -> Result<bool, RepoError> {
        match self.exec(
            "INSERT INTO key_wrap_nonces(key_id, nonce) VALUES (?1,?2)",
            params![b(key.as_bytes()), nonce],
        ) {
            Ok(_) => Ok(true),
            Err(RepoError::Duplicate(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn recovery_status(&self) -> Result<RecoveryStatus, RepoError> {
        let row = self.one(
            "SELECT recovery_state, active_key_id, confirmed_at FROM key_meta WHERE id=1",
            [],
            |r| {
                Ok((
                    en(r, 0, RecoveryState::parse)?,
                    opt_id16(r, 1)?,
                    r.get::<_, Option<i64>>(2)?,
                ))
            },
        )?;
        Ok(match row {
            Some((state, key, confirmed_at)) => RecoveryStatus {
                state,
                active_key_id: key.map(KeyId::from_bytes),
                confirmed_at,
            },
            None => RecoveryStatus::not_configured(),
        })
    }
    fn set_recovery_status(&self, s: &RecoveryStatus) -> Result<(), RepoError> {
        self.exec("INSERT INTO key_meta(id, recovery_state, active_key_id, confirmed_at) VALUES (1,?1,?2,?3) ON CONFLICT(id) DO UPDATE SET recovery_state=excluded.recovery_state, active_key_id=excluded.active_key_id, confirmed_at=excluded.confirmed_at", params![s.state.as_str(), s.active_key_id.map(|k| b(k.as_bytes())), s.confirmed_at])?;
        Ok(())
    }
}

impl AuditRepository for SqliteRepos<'_> {
    fn append_audit(
        &self,
        at: Millis,
        action: &str,
        target: &str,
        detail: &str,
    ) -> Result<(), RepoError> {
        self.exec(
            "INSERT INTO audit_events(at, action, target, detail) VALUES (?1,?2,?3,?4)",
            params![at, action, target, detail],
        )?;
        Ok(())
    }
    fn audit_count(&self) -> Result<u64, RepoError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM audit_events", [], |r| r.get(0))
            .map_err(map_err)?;
        u64::try_from(n).map_err(|_| RepoError::Corrupt("negative count".into()))
    }
}

impl SnapshotRepository for SqliteRepos<'_> {
    fn read_snapshot(&self) -> Result<Snapshot, RepoError> {
        Ok(Snapshot {
            owners: self.many("SELECT owner_id, display_name, created_at, updated_at, revision FROM owners ORDER BY owner_id", [], owner_from)?,
            accounts: self.many(&format!("SELECT {ACCOUNT_COLS} FROM accounts ORDER BY account_id"), [], account_from)?,
            providers: self.many(&format!("SELECT {PROVIDER_COLS} FROM storage_providers ORDER BY provider_id"), [], provider_from)?,
            folders: self.many(&format!("SELECT {FOLDER_COLS} FROM folders ORDER BY folder_id"), [], folder_from)?,
            assets: self.many(&format!("SELECT {ASSET_COLS} FROM file_assets ORDER BY asset_id"), [], asset_from)?,
            entries: self.many(&format!("SELECT {ENTRY_COLS} FROM file_entries ORDER BY entry_id"), [], entry_from)?,
            storage_objects: self.many(&format!("SELECT {OBJECT_COLS} FROM storage_objects ORDER BY storage_object_id"), [], object_from)?,
            key_generations: self.list_generations()?,
            key_chain: self.list_chain()?,
        })
    }
    fn restore_snapshot(&self, s: &Snapshot) -> Result<(), RepoError> {
        if !self.is_empty()? {
            return Err(RepoError::Constraint(
                "restore requires an empty catalog".into(),
            ));
        }
        self.conn
            .execute_batch("PRAGMA defer_foreign_keys = ON;")
            .map_err(map_err)?;
        for o in &s.owners {
            self.insert_owner(o)?;
        }
        for a in &s.accounts {
            self.insert_account(a)?;
        }
        for p in &s.providers {
            self.insert_provider(p)?;
        }
        for f in &s.folders {
            self.insert_folder(f)?;
        }
        for a in &s.assets {
            self.insert_asset(a)?;
        }
        for e in &s.entries {
            self.insert_entry(e)?;
        }
        for o in &s.storage_objects {
            self.insert_object(o)?;
        }
        for g in &s.key_generations {
            self.insert_generation(g)?;
        }
        for c in &s.key_chain {
            self.insert_chain(c)?;
        }
        Ok(())
    }
    fn is_empty(&self) -> Result<bool, RepoError> {
        let n: i64 = self.conn.query_row("SELECT (SELECT COUNT(*) FROM owners) + (SELECT COUNT(*) FROM file_assets) + (SELECT COUNT(*) FROM folders)", [], |r| r.get(0)).map_err(map_err)?;
        Ok(n == 0)
    }
}
