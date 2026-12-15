//! Migration, rollback and recovery tests (INV-13, rule 10, acceptance criterion 3).
use pcs_domain::enums::{CasePolicy, ObjectState};
use pcs_domain::{OwnerId, StorageObjectId};
use pcs_infra_sqlite::migrate::{self, Migration, MigrationError, MIGRATIONS};
use pcs_infra_sqlite::SqliteStore;
use pcs_ports::{with_read, with_write, RepoError, Store};
use rusqlite::Connection;
use tempfile::tempdir;

const LATEST: u32 = 4;

/// Released migrations are immutable. If one of these changes, add a new migration instead.
const PINNED: [(u32, &str); 4] = [
    (1, "3ef2302f986c7984"),
    (2, "8fa3a4ef76ff44b5"),
    (3, "e3e3c094e0d90e57"),
    (4, "a6e8c497a20cebe1"),
];

#[test]
fn released_migrations_are_immutable() {
    assert_eq!(
        MIGRATIONS.len(),
        PINNED.len(),
        "every released migration is pinned"
    );
    for (m, (v, pin)) in MIGRATIONS.iter().zip(PINNED) {
        assert_eq!(m.version, v);
        assert_eq!(
            migrate::checksum(m.sql),
            pin,
            "migration {v} was edited after release"
        );
    }
    assert!(
        MIGRATIONS[2].foreign_keys_off,
        "migration 3 is a table rebuild"
    );
}

fn id(n: u8) -> Vec<u8> {
    vec![n; 16]
}

fn seed_v1(path: &std::path::Path) {
    // A "golden" version-1 database built from migration 1 only, with representative rows.
    let mut c = Connection::open(path).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::migrate(&mut c, None, &MIGRATIONS[..1], 1).unwrap();
    c.execute("INSERT INTO owners VALUES (?1,'Me',1,1,1)", [id(1)])
        .unwrap();
    c.execute(
        "INSERT INTO folders VALUES (?1,?2,NULL,'Personal Storage','personal storage',1,1,NULL,1)",
        rusqlite::params![id(2), id(1)],
    )
    .unwrap();
    c.execute("INSERT INTO file_assets VALUES (?1,?2,'a.txt','txt','text/plain',5,?3,'SHA256',1,'ACTIVE',1,1,NULL,1)", rusqlite::params![id(3), id(1), vec![9u8; 32]]).unwrap();
    c.execute("INSERT INTO file_entries VALUES (?1,?2,?3,?4,'a.txt','a.txt','PRIMARY','ACTIVE',1,1,NULL,1)", rusqlite::params![id(4), id(1), id(3), id(2)]).unwrap();
}

/// A golden version-2 database: v1 rows plus an account, a provider, storage objects in several
/// states and a conflict that references a storage object (foreign key across the rebuilt table).
fn seed_v2(path: &std::path::Path) {
    seed_v1(path);
    let mut c = Connection::open(path).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::migrate(&mut c, None, &MIGRATIONS[..2], 2).unwrap();
    c.execute(
        "INSERT INTO accounts VALUES (?1,?2,'LOCAL_DISK','dev','disk','ACTIVE',1,1,1)",
        rusqlite::params![id(5), id(1)],
    )
    .unwrap();
    c.execute("INSERT INTO storage_providers VALUES (?1,?2,'LOCAL_DISK','disk','CONNECTED','cfg','OFF',1,1,1)", rusqlite::params![id(6), id(5)]).unwrap();
    for (n, state, locator) in [
        (7u8, "PRESENT", Some(vec![1u8, 2, 3])),
        (8, "PENDING", None),
        (9, "MISSING", Some(vec![4u8])),
    ] {
        c.execute(
            "INSERT INTO storage_objects (storage_object_id, asset_id, asset_version, provider_id, locator, locator_version, layout, size_bytes, plaintext_hash, payload_hash, encryption_mode, intent_marker, state, verification, created_at, updated_at, revision) VALUES (?1,?2,1,?3,?4,1,'WHOLE',5,?5,?5,'NONE',?6,?7,'VERIFIED_HASH',1,1,1)",
            rusqlite::params![id(n), id(3), id(6), locator, vec![9u8; 32], format!("marker-{n}"), state],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO conflicts VALUES (?1,?2,?3,?4,'REMOTE_MISSING','OPEN',1,NULL,'d')",
        rusqlite::params![id(10), id(3), id(9), id(6)],
    )
    .unwrap();
}

fn count(c: &Connection, sql: &str) -> i64 {
    c.query_row(sql, [], |r| r.get(0)).unwrap()
}

#[test]
fn golden_v1_database_migrates_to_latest_and_preserves_data() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v1(&db);
    let (store, report) = SqliteStore::open(&db, 100).unwrap();
    assert_eq!((report.from_version, report.to_version), (1, LATEST));
    assert_eq!(report.applied, vec![2, 3, 4]);
    let bak = report
        .backup_path
        .expect("a backup is taken before migrating existing data");
    migrate::verify_database(&bak).unwrap();
    let snap = with_read::<_, RepoError>(&store, |r| r.read_snapshot()).unwrap();
    assert_eq!(
        (snap.owners.len(), snap.assets.len(), snap.entries.len()),
        (1, 1, 1)
    );
    assert_eq!(snap.assets[0].original_name, "a.txt");
    assert_eq!(store.schema_version().unwrap(), LATEST);
    assert!(store.integrity_report().unwrap().is_empty());
    with_write::<_, RepoError>(&store, |r| r.append_audit(1, "test", "t", "d")).unwrap();
}

#[test]
fn golden_v2_database_migrates_to_v3_preserving_rows_and_foreign_keys() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v2(&db);
    let before: Vec<(Vec<u8>, String, String)> = {
        let c = Connection::open(&db).unwrap();
        let mut st = c.prepare("SELECT storage_object_id, state, intent_marker FROM storage_objects ORDER BY storage_object_id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let (store, report) = SqliteStore::open(&db, 200).unwrap();
    assert_eq!(
        (report.from_version, report.applied.clone()),
        (2, vec![3, 4])
    );
    migrate::verify_database(&report.backup_path.unwrap()).unwrap();
    assert!(
        store.integrity_report().unwrap().is_empty(),
        "integrity and foreign keys clean after the rebuild"
    );
    drop(store);

    let c = Connection::open(&db).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    let after: Vec<(Vec<u8>, String, String)> = {
        let mut st = c.prepare("SELECT storage_object_id, state, intent_marker FROM storage_objects ORDER BY storage_object_id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(
        before, after,
        "every storage object survives the rebuild unchanged"
    );
    assert_eq!(
        count(
            &c,
            "SELECT COUNT(*) FROM storage_objects WHERE trash_ref IS NOT NULL"
        ),
        0
    );
    // The conflict still references a storage object that exists.
    assert_eq!(count(&c, "SELECT COUNT(*) FROM conflicts c JOIN storage_objects s ON s.storage_object_id = c.storage_object_id"), 1);
    // Indexes were recreated.
    for ix in ["ix_obj_asset", "ix_obj_provider", "ux_obj_provider_locator"] {
        assert_eq!(
            count(
                &c,
                &format!("SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='{ix}'")
            ),
            1,
            "{ix}"
        );
    }
    // New constraints.
    let trash_no_ref = c.execute(
        "UPDATE storage_objects SET state='TRASHED' WHERE storage_object_id=?1",
        [id(7)],
    );
    assert!(trash_no_ref.is_err(), "TRASHED requires a trash_ref");
    c.execute(
        "UPDATE storage_objects SET state='TRASHED', trash_ref=x'01' WHERE storage_object_id=?1",
        [id(7)],
    )
    .unwrap();
    let dup_locator = c.execute(
        "UPDATE storage_objects SET locator=x'010203' WHERE storage_object_id=?1",
        [id(9)],
    );
    assert!(
        dup_locator.is_err(),
        "one catalog row per provider location"
    );
    // Foreign keys are enforced again (the rebuild ran with them off).
    let orphan = c.execute(
        "INSERT INTO conflicts VALUES (?1,NULL,?2,NULL,'REMOTE_MISSING','OPEN',1,NULL,'d')",
        rusqlite::params![id(11), id(99)],
    );
    assert!(orphan.is_err(), "foreign keys enforced after migration 3");
}

#[test]
fn store_round_trips_trash_ref_and_case_policy_after_migration() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v2(&db);
    let (store, _) = SqliteStore::open(&db, 300).unwrap();
    let oid = StorageObjectId::from_bytes([7; 16]);
    let owner = OwnerId::from_bytes([1; 16]);
    assert_eq!(
        with_read::<_, RepoError>(&store, |r| r.case_policy(owner)).unwrap(),
        CasePolicy::Insensitive,
        "O-1 default"
    );
    with_write::<_, RepoError>(&store, |r| {
        let mut o = r.get_object(oid)?.unwrap();
        o.mark_trashed(vec![0xAB, 0xCD], 301)
            .map_err(|e| RepoError::Constraint(e.to_string()))?;
        r.update_object(&o)?;
        r.set_case_policy(owner, CasePolicy::Sensitive, 302)
    })
    .unwrap();
    let o = with_read::<_, RepoError>(&store, |r| r.get_object(oid))
        .unwrap()
        .unwrap();
    assert_eq!(
        (o.state, o.trash_ref),
        (ObjectState::Trashed, Some(vec![0xAB, 0xCD]))
    );
    assert_eq!(
        with_read::<_, RepoError>(&store, |r| r.case_policy(owner)).unwrap(),
        CasePolicy::Sensitive
    );
}

#[test]
fn fresh_database_gets_every_migration_and_no_backup() {
    let dir = tempdir().unwrap();
    let (store, report) = SqliteStore::open(&dir.path().join("c.db"), 1).unwrap();
    assert_eq!(report.applied, vec![1, 2, 3, 4]);
    assert!(report.backup_path.is_none());
    assert_eq!(store.schema_version().unwrap(), LATEST);
    drop(store);
    let (_s, again) = SqliteStore::open(&dir.path().join("c.db"), 2).unwrap();
    assert!(again.applied.is_empty());
}

#[test]
fn failing_migration_rolls_back_and_leaves_a_valid_backup() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v1(&db);
    let bad = Migration {
        version: LATEST + 1,
        name: "broken",
        sql: "CREATE TABLE half_done(x INTEGER); INSERT INTO table_that_does_not_exist VALUES (1);",
        foreign_keys_off: false,
    };
    let mut all: Vec<Migration> = MIGRATIONS.to_vec();
    all.push(bad);
    let err = SqliteStore::open_with(&db, &all, 5)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!("migration {}", LATEST + 1)) && err.contains("rolled back"),
        "{err}"
    );
    let c = Connection::open(&db).unwrap();
    assert_eq!(
        migrate::current_version(&c).unwrap(),
        LATEST,
        "earlier migrations committed separately"
    );
    assert_eq!(
        count(
            &c,
            "SELECT COUNT(*) FROM sqlite_master WHERE name='half_done'"
        ),
        0,
        "no partial schema"
    );
    assert_eq!(
        count(&c, "SELECT COUNT(*) FROM file_assets"),
        1,
        "user data intact"
    );
    let backups: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.contains(".pre-migrate-") && n.ends_with(".bak")
        })
        .collect();
    assert!(!backups.is_empty());
    for b in backups {
        migrate::verify_database(&b.path()).unwrap();
    }
}

#[test]
fn table_rebuild_that_breaks_foreign_keys_is_rolled_back_and_foreign_keys_are_restored() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v2(&db);
    let mut c = Connection::open(&db).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::migrate(&mut c, None, MIGRATIONS, 1).unwrap();
    // A rebuild that drops a parent table referenced by conflicts and storage_objects.
    let bad = Migration {
        version: LATEST + 1,
        name: "bad_rebuild",
        sql: "DROP TABLE file_assets; CREATE TABLE file_assets(asset_id BLOB PRIMARY KEY);",
        foreign_keys_off: true,
    };
    let mut all: Vec<Migration> = MIGRATIONS.to_vec();
    all.push(bad);
    let e = migrate::migrate(&mut c, None, &all, 2)
        .unwrap_err()
        .to_string();
    assert!(
        e.contains("foreign_key_check") && e.contains(&format!("migration {}", LATEST + 1)),
        "{e}"
    );
    assert_eq!(
        count(&c, "PRAGMA foreign_keys"),
        1,
        "foreign keys switched back on after the failed rebuild"
    );
    assert_eq!(migrate::current_version(&c).unwrap(), LATEST);
    assert_eq!(
        count(&c, "SELECT COUNT(*) FROM file_assets"),
        1,
        "the dropped table is back: the transaction rolled back"
    );
}

#[test]
fn corrupted_database_can_be_restored_from_the_verified_backup_without_deleting_the_damaged_file() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v1(&db);
    let (store, report) = SqliteStore::open(&db, 10).unwrap();
    drop(store);
    let bak = report.backup_path.unwrap();
    std::fs::write(
        &db,
        b"this is not a sqlite database at all, it was overwritten",
    )
    .unwrap();
    assert!(migrate::verify_database(&db).is_err());
    let damaged = migrate::restore_from_backup(&bak, &db).unwrap();
    assert!(damaged.exists(), "the damaged file is kept for inspection");
    migrate::verify_database(&db).unwrap();
    let c = Connection::open(&db).unwrap();
    assert_eq!(
        count(&c, "SELECT COUNT(*) FROM file_assets"),
        1,
        "data came back from the backup"
    );
    assert!(matches!(
        migrate::restore_from_backup(&bak, &db),
        Err(MigrationError::Restore(_))
    ));
}

#[test]
fn modified_applied_migration_is_detected_and_newer_database_is_refused() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("c.db");
    let (store, _) = SqliteStore::open(&db, 1).unwrap();
    drop(store);
    let mut tampered: Vec<Migration> = MIGRATIONS.to_vec();
    tampered[0] = Migration {
        sql: "CREATE TABLE evil(x);",
        ..tampered[0]
    };
    let e = SqliteStore::open_with(&db, &tampered, 2)
        .unwrap_err()
        .to_string();
    assert!(e.contains("modified after it was applied"), "{e}");
    let mut c = Connection::open(&db).unwrap();
    c.execute(
        "INSERT INTO schema_migrations VALUES (99,'future','x',1)",
        [],
    )
    .unwrap();
    let e = migrate::migrate(&mut c, None, MIGRATIONS, 3).unwrap_err();
    assert!(matches!(
        e,
        MigrationError::DatabaseNewerThanApp {
            found: 99,
            supported: LATEST
        }
    ));
}

#[test]
fn live_backup_api_produces_a_verified_copy() {
    let dir = tempdir().unwrap();
    let (store, _) = SqliteStore::open(&dir.path().join("c.db"), 1).unwrap();
    let dest = dir.path().join("live.bak");
    store.backup_to(&dest).unwrap();
    migrate::verify_database(&dest).unwrap();
    assert!(
        store.backup_to(&dest).is_err(),
        "refuses to overwrite an existing backup"
    );
    let _ = &store as &dyn Store;
}
