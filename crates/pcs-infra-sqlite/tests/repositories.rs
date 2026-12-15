//! Repository behavior, schema invariants and transaction semantics.
use pcs_domain::catalog::*;
use pcs_domain::enums::*;
use pcs_domain::storage::{Account, EncryptionMeta, StorageObject, StorageProvider};
use pcs_domain::transfer::*;
use pcs_domain::*;
use pcs_infra_sqlite::{SqliteNonceLedger, SqliteStore};
use pcs_ports::*;
use std::sync::Arc;
use tempfile::{tempdir, TempDir};
use uuid::Uuid;

fn u(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

struct Fx {
    _dir: TempDir,
    store: Arc<SqliteStore>,
    owner: OwnerId,
    root: FolderId,
    provider: ProviderId,
}

fn fx() -> Fx {
    let dir = tempdir().unwrap();
    let (store, _) = SqliteStore::open(&dir.path().join("c.db"), 1).unwrap();
    let store = Arc::new(store);
    let owner = OwnerId::from_uuid(u(1));
    let root = FolderId::from_uuid(u(2));
    let provider = ProviderId::from_uuid(u(4));
    with_write::<_, RepoError>(store.as_ref(), |r| {
        r.insert_owner(&Owner {
            owner_id: owner,
            display_name: "me".into(),
            created_at: 1,
            updated_at: 1,
            revision: 1,
        })?;
        r.insert_folder(&Folder::new_root(root, owner, CasePolicy::Insensitive, 1))?;
        r.insert_account(&Account {
            account_id: AccountId::from_uuid(u(3)),
            owner_id: owner,
            provider_type: ProviderType::LocalDisk,
            external_ref: "dev".into(),
            display_name: "disk".into(),
            status: AccountStatus::Active,
            created_at: 1,
            updated_at: 1,
            revision: 1,
        })?;
        r.insert_provider(&StorageProvider {
            provider_id: provider,
            account_id: AccountId::from_uuid(u(3)),
            provider_type: ProviderType::LocalDisk,
            display_name: "disk".into(),
            connection_status: ConnectionStatus::Connected,
            configuration_ref: "cfg".into(),
            encryption_policy: EncryptionPolicy::Off,
            created_at: 1,
            updated_at: 1,
            revision: 1,
        })
    })
    .unwrap();
    Fx {
        _dir: dir,
        store,
        owner,
        root,
        provider,
    }
}

fn add_file(f: &Fx, n: u128, name: &str) -> (FileAsset, FileEntry) {
    let a = FileAsset::new(
        AssetId::from_uuid(u(100 + n)),
        f.owner,
        name,
        "text/plain",
        3,
        Some(Sha256Digest([n as u8; 32])),
        5,
    )
    .unwrap();
    let e = FileEntry::new(
        EntryId::from_uuid(u(200 + n)),
        f.owner,
        a.asset_id,
        f.root,
        name,
        EntryKind::Primary,
        CasePolicy::Insensitive,
        5,
    )
    .unwrap();
    with_write::<_, RepoError>(f.store.as_ref(), |r| {
        r.insert_asset(&a)?;
        r.insert_entry(&e)
    })
    .unwrap();
    (a, e)
}

#[test]
fn storage_object_and_asset_tables_have_no_folder_or_entry_columns() {
    // INV-31 and ADR-0014: content identity and physical copies know nothing about folders.
    let f = fx();
    for table in ["storage_objects", "file_assets"] {
        let cols = f.store.table_columns(table).unwrap();
        assert!(
            !cols
                .iter()
                .any(|c| c.contains("folder") || c.contains("entry")),
            "{table} columns: {cols:?}"
        );
    }
    assert!(f
        .store
        .table_columns("file_entries")
        .unwrap()
        .contains(&"parent_folder_id".to_string()));
}

#[test]
fn foreign_keys_are_enforced() {
    let f = fx();
    let orphan = FileEntry::new(
        EntryId::from_uuid(u(9)),
        f.owner,
        AssetId::from_uuid(u(999)),
        f.root,
        "x",
        EntryKind::Primary,
        CasePolicy::Insensitive,
        1,
    )
    .unwrap();
    let e = with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_entry(&orphan)).unwrap_err();
    assert!(matches!(e, RepoError::Constraint(_)), "{e:?}");
}

#[test]
fn sibling_names_are_unique_among_live_entries_but_reusable_after_trash() {
    let f = fx();
    let (_a, e) = add_file(&f, 1, "Report.pdf");
    let (a2, _) = (
        FileAsset::new(AssetId::from_uuid(u(150)), f.owner, "x", "t", 1, None, 1).unwrap(),
        (),
    );
    with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_asset(&a2)).unwrap();
    let dup = FileEntry::new(
        EntryId::from_uuid(u(250)),
        f.owner,
        a2.asset_id,
        f.root,
        "report.PDF",
        EntryKind::Primary,
        CasePolicy::Insensitive,
        1,
    )
    .unwrap();
    let err = with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_entry(&dup)).unwrap_err();
    assert!(matches!(err, RepoError::Duplicate(_)), "{err:?}");
    let mut trashed = e.clone();
    trashed.status = EntryStatus::Trashed;
    trashed.deleted_at = Some(9);
    trashed.revision += 1;
    with_write::<_, RepoError>(f.store.as_ref(), |r| {
        r.update_entry(&trashed)?;
        r.insert_entry(&dup)
    })
    .unwrap();
}

#[test]
fn a_failed_unit_of_work_rolls_back_everything() {
    let f = fx();
    let a = FileAsset::new(
        AssetId::from_uuid(u(300)),
        f.owner,
        "gone.txt",
        "t",
        1,
        None,
        1,
    )
    .unwrap();
    let res = with_write::<(), RepoError>(f.store.as_ref(), |r| {
        r.insert_asset(&a)?;
        Err(RepoError::Constraint("boom".into()))
    });
    assert!(res.is_err());
    let found = with_read::<_, RepoError>(f.store.as_ref(), |r| r.get_asset(a.asset_id)).unwrap();
    assert!(
        found.is_none(),
        "INV-12: a failure leaves no partial catalog change"
    );
}

#[test]
fn keyset_pagination_walks_every_entry_exactly_once() {
    let f = fx();
    for n in 1..=25u128 {
        add_file(&f, n, &format!("file{n:02}.txt"));
    }
    let mut seen = vec![];
    let mut cursor: Option<EntryCursor> = None;
    loop {
        let page = with_read::<_, RepoError>(f.store.as_ref(), |r| {
            r.list_entries(f.root, cursor.as_ref(), 10)
        })
        .unwrap();
        if page.is_empty() {
            break;
        }
        cursor = page.last().map(|e| EntryCursor {
            name_normalized: e.name_normalized.clone(),
            entry_id: e.entry_id,
        });
        seen.extend(page.into_iter().map(|e| e.name));
    }
    assert_eq!(seen.len(), 25);
    let mut sorted = seen.clone();
    sorted.sort();
    assert_eq!(seen, sorted);
}

#[test]
fn storage_object_round_trips_with_encryption_metadata_and_marker_is_unique() {
    let f = fx();
    let (a, _) = add_file(&f, 1, "a.bin");
    let mut o = StorageObject::new_pending(
        StorageObjectId::from_uuid(u(500)),
        a.asset_id,
        1,
        f.provider,
        Sha256Digest([1; 32]),
        3,
        "marker-1".into(),
        7,
    );
    o.encryption_mode = EncryptionMode::PcsEnvelopeV1;
    o.encryption = Some(EncryptionMeta {
        key_id: KeyId::from_uuid(u(77)),
        scheme_version: 1,
        envelope_version: 1,
        wrap_nonce: vec![1; 12],
        wrapped_dek: vec![2; 48],
    });
    with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_object(&o)).unwrap();
    let back = with_read::<_, RepoError>(f.store.as_ref(), |r| r.get_object(o.storage_object_id))
        .unwrap()
        .unwrap();
    assert_eq!(back, o);
    let by_marker =
        with_read::<_, RepoError>(f.store.as_ref(), |r| r.find_object_by_marker("marker-1"))
            .unwrap();
    assert!(by_marker.is_some());
    let mut dup = o.clone();
    dup.storage_object_id = StorageObjectId::from_uuid(u(501));
    let e = with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_object(&dup)).unwrap_err();
    assert!(
        matches!(e, RepoError::Duplicate(_)),
        "marker must be unique: {e:?}"
    );
}

#[test]
fn encrypted_object_without_key_material_is_rejected_by_the_schema() {
    let f = fx();
    let (a, _) = add_file(&f, 1, "a.bin");
    let mut o = StorageObject::new_pending(
        StorageObjectId::from_uuid(u(510)),
        a.asset_id,
        1,
        f.provider,
        Sha256Digest([1; 32]),
        3,
        "m2".into(),
        7,
    );
    o.encryption_mode = EncryptionMode::PcsEnvelopeV1; // but no key id, no wrapped DEK
    let e = with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_object(&o)).unwrap_err();
    assert!(matches!(e, RepoError::Constraint(_)), "{e:?}");
}

#[test]
fn only_one_active_job_per_idempotency_key() {
    let f = fx();
    let (a, _) = add_file(&f, 1, "a.bin");
    let key = idempotency_key(Operation::Upload, a.asset_id, 1, "p");
    let j1 = TransferJob::new(
        JobId::from_uuid(u(600)),
        Operation::Upload,
        a.asset_id,
        1,
        Some(f.provider),
        None,
        None,
        None,
        key.clone(),
        3,
        3,
        1,
    );
    let j2 = TransferJob::new(
        JobId::from_uuid(u(601)),
        Operation::Upload,
        a.asset_id,
        1,
        Some(f.provider),
        None,
        None,
        None,
        key.clone(),
        3,
        3,
        1,
    );
    with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_job(&j1)).unwrap();
    let e = with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_job(&j2)).unwrap_err();
    assert!(matches!(e, RepoError::Duplicate(_)), "{e:?}");
    // After the first job ends, the key may be used again.
    let done = j1
        .apply(
            JobEvent::Schedule {
                lease: Lease {
                    id: "w".into(),
                    expires_at: 99,
                },
            },
            2,
        )
        .unwrap()
        .apply(JobEvent::PermanentError { code: "X".into() }, 3)
        .unwrap();
    with_write::<_, RepoError>(f.store.as_ref(), |r| {
        r.update_job(&done)?;
        r.insert_job(&j2)
    })
    .unwrap();
}

#[test]
fn database_enforces_guard_g1_and_g4_on_upload_jobs() {
    let f = fx();
    let (a, _) = add_file(&f, 1, "a.bin");
    let mut j = TransferJob::new(
        JobId::from_uuid(u(610)),
        Operation::Upload,
        a.asset_id,
        1,
        Some(f.provider),
        None,
        None,
        None,
        "k610".into(),
        3,
        3,
        1,
    );
    // In flight, not running, no reconciliation pending: the schema must refuse it.
    j.remote_outcome = RemoteOutcome::InFlight;
    let e = with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_job(&j)).unwrap_err();
    assert!(matches!(e, RepoError::Constraint(_)), "{e:?}");
    j.reconciliation = Reconciliation::Required;
    with_write::<_, RepoError>(f.store.as_ref(), |r| r.insert_job(&j)).unwrap();
}

#[test]
fn nonce_ledger_claims_each_nonce_once_per_key() {
    let f = fx();
    let ledger = SqliteNonceLedger(f.store.clone());
    let k1 = KeyId::from_uuid(u(1));
    let k2 = KeyId::from_uuid(u(2));
    assert!(ledger.claim(k1, &[7; 12]).unwrap());
    assert!(
        !ledger.claim(k1, &[7; 12]).unwrap(),
        "same key, same nonce: refused"
    );
    assert!(
        ledger.claim(k2, &[7; 12]).unwrap(),
        "same nonce under another key is a different pair"
    );
    assert!(ledger.claim(k1, &[8; 12]).unwrap());
}

#[test]
fn recovery_status_defaults_to_not_configured_and_persists() {
    let f = fx();
    let s = with_read::<_, RepoError>(f.store.as_ref(), |r| r.recovery_status()).unwrap();
    assert_eq!(s.state, RecoveryState::NotConfigured);
    let mut s2 = s.clone();
    s2.key_generated(KeyId::from_uuid(u(5)));
    with_write::<_, RepoError>(f.store.as_ref(), |r| r.set_recovery_status(&s2)).unwrap();
    let back = with_read::<_, RepoError>(f.store.as_ref(), |r| r.recovery_status()).unwrap();
    assert_eq!(back, s2);
}

#[test]
fn snapshot_restore_requires_an_empty_catalog_and_round_trips() {
    let src = fx();
    add_file(&src, 1, "a.txt");
    let snap = with_read::<_, RepoError>(src.store.as_ref(), |r| r.read_snapshot()).unwrap();
    // Restoring into a catalog that already has data is refused.
    let e =
        with_write::<_, RepoError>(src.store.as_ref(), |r| r.restore_snapshot(&snap)).unwrap_err();
    assert!(matches!(e, RepoError::Constraint(_)), "{e:?}");
    let dir = tempdir().unwrap();
    let (empty, _) = SqliteStore::open(&dir.path().join("e.db"), 1).unwrap();
    with_write::<_, RepoError>(&empty, |r| r.restore_snapshot(&snap)).unwrap();
    let again = with_read::<_, RepoError>(&empty, |r| r.read_snapshot()).unwrap();
    assert_eq!(again, snap);
}
