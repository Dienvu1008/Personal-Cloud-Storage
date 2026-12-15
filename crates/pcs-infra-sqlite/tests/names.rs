//! NFC and case-folding behavior through the catalog (C-4, O-1): N-4, N-5, CF-9.
use pcs_domain::catalog::*;
use pcs_domain::enums::*;
use pcs_domain::names::name_key;
use pcs_domain::*;
use pcs_infra_sqlite::SqliteStore;
use pcs_ports::*;
use tempfile::tempdir;
use uuid::Uuid;

const P: CasePolicy = CasePolicy::Insensitive;

fn setup() -> (tempfile::TempDir, SqliteStore, OwnerId, FolderId) {
    let dir = tempdir().unwrap();
    let (store, _) = SqliteStore::open(&dir.path().join("c.db"), 1).unwrap();
    let owner = OwnerId::from_uuid(Uuid::from_u128(1));
    let root = FolderId::from_uuid(Uuid::from_u128(2));
    with_write::<_, RepoError>(&store, |r| {
        r.insert_owner(&Owner {
            owner_id: owner,
            display_name: "me".into(),
            created_at: 1,
            updated_at: 1,
            revision: 1,
        })?;
        r.insert_folder(&Folder::new_root(root, owner, P, 1))
    })
    .unwrap();
    (dir, store, owner, root)
}

fn add(
    store: &SqliteStore,
    owner: OwnerId,
    root: FolderId,
    n: u128,
    name: &str,
) -> Result<FileEntry, RepoError> {
    let a = FileAsset::new(
        AssetId::from_uuid(Uuid::from_u128(100 + n)),
        owner,
        name,
        "text/plain",
        1,
        None,
        1,
    )
    .unwrap();
    let e = FileEntry::new(
        EntryId::from_uuid(Uuid::from_u128(200 + n)),
        owner,
        a.asset_id,
        root,
        name,
        EntryKind::Primary,
        P,
        1,
    )
    .unwrap();
    with_write::<_, RepoError>(store, |r| {
        r.insert_asset(&a)?;
        r.insert_entry(&e)
    })?;
    Ok(e)
}

#[test]
fn n4_lookup_with_either_normal_form_finds_the_entry() {
    let (_d, store, owner, root) = setup();
    add(&store, owner, root, 1, "Caf\u{e9}.txt").unwrap();
    for query in ["Caf\u{e9}.txt", "Cafe\u{301}.txt", "CAFE\u{301}.TXT"] {
        let found =
            with_read::<_, RepoError>(&store, |r| r.find_live_entry(root, &name_key(query, P)))
                .unwrap();
        assert!(found.is_some(), "query {query:?}");
    }
}

#[test]
fn n5_cf9_colliding_siblings_are_refused_and_nothing_changes() {
    let (_d, store, owner, root) = setup();
    add(&store, owner, root, 1, "stra\u{df}e.txt").unwrap();
    for (n, colliding) in [
        (2u128, "STRASSE.txt"),
        (3, "Stra\u{df}e.TXT"),
        (4, "STRA\u{1e9e}E.txt"),
    ] {
        let e = add(&store, owner, root, n, colliding).unwrap_err();
        assert!(matches!(e, RepoError::Duplicate(_)), "{colliding}: {e:?}");
    }
    add(&store, owner, root, 5, "Cafe\u{301}").unwrap();
    assert!(
        matches!(
            add(&store, owner, root, 6, "Caf\u{e9}").unwrap_err(),
            RepoError::Duplicate(_)
        ),
        "NFC collision"
    );
    // Nothing was merged or overwritten: exactly the two original entries and their assets remain.
    let snap = with_read::<_, RepoError>(&store, |r| r.read_snapshot()).unwrap();
    assert_eq!(snap.entries.len(), 2);
    assert_eq!(
        snap.assets.len(),
        2,
        "failed units of work left no orphan asset"
    );
    let names: Vec<_> = snap.entries.iter().map(|e| e.name.clone()).collect();
    assert!(
        names.contains(&"stra\u{df}e.txt".to_string()) && names.contains(&"Caf\u{e9}".to_string()),
        "{names:?}"
    );
}

#[test]
fn turkish_dotless_and_dotted_i_are_distinct_siblings() {
    let (_d, store, owner, root) = setup();
    add(&store, owner, root, 1, "file-i").unwrap();
    add(&store, owner, root, 2, "file-\u{131}").unwrap();
    add(&store, owner, root, 3, "file-\u{130}").unwrap();
    assert!(matches!(
        add(&store, owner, root, 4, "FILE-I").unwrap_err(),
        RepoError::Duplicate(_)
    ));
}
