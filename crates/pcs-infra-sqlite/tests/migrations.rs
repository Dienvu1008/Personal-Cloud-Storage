//! Migration, rollback and recovery tests (INV-13, rule 10, acceptance criterion 3).
use pcs_infra_sqlite::migrate::{self, Migration, MigrationError, MIGRATIONS};
use pcs_infra_sqlite::SqliteStore;
use pcs_ports::{with_read, with_write, RepoError, Store};
use rusqlite::Connection;
use tempfile::tempdir;

/// Released migrations are immutable. If one of these changes, add a new migration instead.
const PINNED: [(u32, &str); 2] = [(1, "3ef2302f986c7984"), (2, "8fa3a4ef76ff44b5")];

#[test]
fn released_migrations_are_immutable() {
    for (m, (v, pin)) in MIGRATIONS.iter().zip(PINNED) {
        assert_eq!(m.version, v);
        assert_eq!(
            migrate::checksum(m.sql),
            pin,
            "migration {v} was edited after release"
        );
    }
}

fn seed_v1(path: &std::path::Path) {
    // Build a "golden" version-1 database from migration 1 only, with representative rows.
    let mut c = Connection::open(path).unwrap();
    c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrate::migrate(&mut c, None, &MIGRATIONS[..1], 1).unwrap();
    let id = |n: u8| vec![n; 16];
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

#[test]
fn golden_v1_database_migrates_to_latest_and_preserves_data() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v1(&db);
    let (store, report) = SqliteStore::open(&db, 100).unwrap();
    assert_eq!(report.from_version, 1);
    assert_eq!(report.to_version, 2);
    assert_eq!(report.applied, vec![2]);
    let bak = report
        .backup_path
        .expect("a backup is taken before migrating existing data");
    assert!(bak.exists());
    migrate::verify_database(&bak).unwrap();
    // User data survived and is readable through the repositories.
    let owners = with_read::<_, RepoError>(&store, |r| r.read_snapshot()).unwrap();
    assert_eq!(owners.owners.len(), 1);
    assert_eq!(owners.assets.len(), 1);
    assert_eq!(owners.entries.len(), 1);
    assert_eq!(owners.assets[0].original_name, "a.txt");
    assert_eq!(store.schema_version().unwrap(), 2);
    assert!(store.integrity_report().unwrap().is_empty());
    // The new tables exist and are usable.
    with_write::<_, RepoError>(&store, |r| r.append_audit(1, "test", "t", "d")).unwrap();
}

#[test]
fn fresh_database_gets_every_migration_and_no_backup() {
    let dir = tempdir().unwrap();
    let (store, report) = SqliteStore::open(&dir.path().join("c.db"), 1).unwrap();
    assert_eq!(report.applied, vec![1, 2]);
    assert!(report.backup_path.is_none());
    assert_eq!(store.schema_version().unwrap(), 2);
    // Re-opening applies nothing.
    drop(store);
    let (_s, again) = SqliteStore::open(&dir.path().join("c.db"), 2).unwrap();
    assert!(again.applied.is_empty());
}

#[test]
fn failing_migration_rolls_back_and_leaves_a_valid_backup() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v1(&db);
    // Version 3 creates a table and then fails: nothing from it may remain.
    let bad = Migration {
        version: 3,
        name: "broken",
        sql: "CREATE TABLE half_done(x INTEGER); INSERT INTO table_that_does_not_exist VALUES (1);",
    };
    let mut all: Vec<Migration> = MIGRATIONS.to_vec();
    all.push(bad);
    let err = SqliteStore::open_with(&db, &all, 5)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("migration 3") && err.contains("rolled back"),
        "{err}"
    );
    // Version 2 was applied (its own transaction), version 3 left no trace.
    let c = Connection::open(&db).unwrap();
    assert_eq!(migrate::current_version(&c).unwrap(), 2);
    let leftover: i64 = c
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name='half_done'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        leftover, 0,
        "a failed migration must not leave partial schema"
    );
    let rows: i64 = c
        .query_row("SELECT COUNT(*) FROM file_assets", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 1, "user data intact");
    // The pre-migration backup exists and is valid.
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
fn corrupted_database_can_be_restored_from_the_verified_backup_without_deleting_the_damaged_file() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("catalog.db");
    seed_v1(&db);
    let (store, report) = SqliteStore::open(&db, 10).unwrap();
    drop(store);
    let bak = report.backup_path.unwrap();
    // Corrupt the live database file.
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
    let n: i64 = c
        .query_row("SELECT COUNT(*) FROM file_assets", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 1, "data came back from the backup");
    // Restoring again must refuse to overwrite the preserved damaged file.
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
    // A database from a future version is refused rather than damaged.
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
            supported: 2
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
