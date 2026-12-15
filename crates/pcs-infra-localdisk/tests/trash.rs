//! Local Disk trash, restore and purge on the managed root: T-2..T-16 and AT-8 for trash steps.
//! T-1 needs the catalog use case (M3); see the M2.4 evidence. User-directory variants run in M2.5.
mod common;

use common::*;
use pcs_domain::delete::Confirmation;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::AssetId;
use pcs_infra_localdisk::provider::TRASH_DIR;
use pcs_infra_localdisk::{
    ChunkHook, IoHooks, LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind,
};
use pcs_ports::*;
use pcs_testkit::{block_on, ScriptedFailpoints, TestDir};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn hints() -> ObjectHints {
    ObjectHints {
        asset_id: AssetId::from_bytes([0xA5; 16]),
        asset_version: 3,
        name: "Caf\u{e9} photo.jpg".into(),
    }
}

/// Puts object `n` with marker `m` and clear hints. Returns (locator, bytes).
fn seed(p: &LocalDiskProvider, dir: &TestDir, n: u8, len: usize) -> (ProviderLocator, Vec<u8>) {
    let data = pattern(len, n);
    let mut req = put_req(dir, n, &data, "m");
    req.hints = Some(hints());
    (put_ok(p, req).0, data)
}

fn trash(p: &LocalDiskProvider, loc: &ProviderLocator) -> TrashRef {
    block_on(p.trash(loc.clone(), ctx("trash")))
        .unwrap_or_else(|e| panic!("trash: {e}"))
        .trash
}

fn restore(
    p: &LocalDiskProvider,
    t: &TrashRef,
    alternative: Option<ProviderLocator>,
) -> PResult<RestoreOutcome> {
    block_on(p.restore(
        RestoreRequest {
            trash: t.clone(),
            alternative,
        },
        ctx("restore"),
    ))
}

fn purge(p: &LocalDiskProvider, t: &TrashRef, c: Confirmation) -> PResult<PurgeOutcome> {
    block_on(p.purge(
        PurgeConfirmation {
            trash: t.clone(),
            confirmed: c,
        },
        ctx("purge"),
    ))
}

fn trash_list(p: &LocalDiskProvider) -> Vec<TrashItem> {
    block_on(p.list_trash(ctx("lt"))).unwrap_or_else(|e| panic!("list_trash: {e}"))
}

fn item_dir(root: &Path, t: &TrashRef) -> PathBuf {
    root.join(TRASH_DIR)
        .join(std::str::from_utf8(&t.0).unwrap())
}

/// Item directories (and stray entries) in the trash folder, without the ownership file and README.
fn trash_entries(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(TRASH_DIR))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "PCS-RESERVED.pcs" && n != "README.txt")
        .collect();
    v.sort();
    v
}

/// The journal's raw `key=value` lines (values left escaped).
fn journal(dir: &Path) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(dir.join("meta.pcs")).unwrap();
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("pcs-meta 1"));
    lines
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn read_back(p: &LocalDiskProvider, dir: &TestDir, loc: &ProviderLocator, name: &str) -> Vec<u8> {
    let temp = dir.path().join(name);
    get_to(p, loc, &temp).unwrap_or_else(|e| panic!("get: {e}"));
    std::fs::read(&temp).unwrap()
}

fn exists(p: &LocalDiskProvider, loc: &ProviderLocator) -> bool {
    block_on(p.verify(loc.clone(), VerifyLevel::Size, ctx("v")))
        .unwrap()
        .exists
}

fn crash(point: &'static str) -> OpContext {
    ctx("crash").with_failpoints(Arc::new(ScriptedFailpoints::crash_at(&[point])))
}

fn reopen(root: &Path, hooks: Arc<dyn IoHooks>) -> (LocalDiskProvider, RecoveryReport) {
    open_with(root, LocalDiskConfig::default(), hooks)
}

use pcs_infra_localdisk::RecoveryReport;

fn every_file(root: &Path) -> Vec<String> {
    fn walk(base: &Path, p: &Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(p).unwrap() {
            let e = e.unwrap();
            let path = e.path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.push(
                    path.strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
    }
    let mut v = Vec::new();
    walk(root, root, &mut v);
    v.sort();
    v
}

#[test]
fn t2_trash_moves_only_the_physical_object() {
    let dir = TestDir::new("ld-t2");
    let p = open_managed(&dir);
    let (keep, _) = seed(&p, &dir, 1, 100);
    let (loc, _) = seed(&p, &dir, 2, 100);
    let before = every_file(p.root());
    let t = trash(&p, &loc);
    let after = every_file(p.root());
    let name = std::str::from_utf8(&t.0).unwrap();
    let removed: Vec<_> = before.iter().filter(|f| !after.contains(f)).collect();
    let added: Vec<_> = after.iter().filter(|f| !before.contains(f)).collect();
    assert_eq!(removed.len(), 2, "object and sidecar: {removed:?}");
    assert!(removed.iter().all(|f| f.starts_with("objects/")));
    assert_eq!(
        added,
        vec![
            &format!(".pcs-trash/{name}/meta.pcs"),
            &format!(".pcs-trash/{name}/payload")
        ]
    );
    assert!(exists(&p, &keep), "other objects untouched");
    assert!(!exists(&p, &loc));
    // The trashed object is not listed as stored and is not findable (T-16 for listings).
    assert_eq!(list_all(&p, 10).len(), 1);
    assert_eq!(
        block_on(p.find_by_marker("m".into(), ctx("f")))
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn t3_t8_trash_and_restore_round_trip_after_restart() {
    let dir = TestDir::new("ld-t3");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let (loc, data) = seed(&p, &dir, 1, 2 * 1024 * 1024 + 9);
    let t = trash(&p, &loc);
    let item = item_dir(&root, &t);

    // T-8: the journal records everything needed to restore, and no file content.
    let j = journal(&item);
    for key in [
        "trash_id",
        "state",
        "method",
        "provider",
        "object_kind",
        "original_locator",
        "original_relative_path",
        "size",
        "payload_hash",
        "trashed_at",
        "marker",
        "hint_name",
    ] {
        assert!(j.contains_key(key), "journal lacks {key}: {j:?}");
    }
    assert_eq!(j["state"], "TRASHED");
    assert_eq!(j["method"], "rename");
    assert_eq!(j["size"], data.len().to_string());
    assert_eq!(j["payload_hash"], sha256(&data).to_hex());
    assert_eq!(j["provider"], "local-disk-managed");

    let listed = trash_list(&p);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, TrashItemState::Trashed);
    assert_eq!(listed[0].original_locator.as_ref(), Some(&loc));
    assert_eq!(listed[0].size, Some(data.len() as u64));
    assert_eq!(listed[0].payload_hash, Some(sha256(&data)));
    assert!(listed[0].trashed_at.is_some());

    // Restore from the journal alone, in a new provider instance.
    drop(p);
    let (p, report) = reopen(&root, Arc::new(NoHooks));
    assert!(report.trash_notes.is_empty(), "{:?}", report.trash_notes);
    let r = restore(&p, &t, None).unwrap();
    assert_eq!(r.locator, loc);
    assert_eq!(
        read_back(&p, &dir, &loc, "back.tmp"),
        data,
        "T-3 identical bytes"
    );
    // The sidecar was rebuilt: marker and hints are back.
    let m = block_on(p.object_metadata(loc.clone(), ctx("m"))).unwrap();
    assert_eq!(m.marker.as_deref(), Some("m"));
    assert_eq!(m.hints, Some(hints()));
    assert_eq!(trash_list(&p), vec![]);
    assert_eq!(trash_entries(&root), Vec::<String>::new());
    assert_eq!(
        block_on(p.verify(loc, VerifyLevel::Hash, ctx("v")))
            .unwrap()
            .payload_hash,
        Some(sha256(&data))
    );
}

#[test]
fn t4_restore_recreates_missing_parent_directories() {
    let dir = TestDir::new("ld-t4");
    let p = open_managed(&dir);
    let (loc, data) = seed(&p, &dir, 1, 10);
    let shard = object_path(p.root(), &loc).parent().unwrap().to_path_buf();
    let t = trash(&p, &loc);
    std::fs::remove_dir(&shard).unwrap(); // empty now
    restore(&p, &t, None).unwrap();
    assert!(shard.is_dir());
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data);
}

#[test]
fn t5_restore_onto_an_occupied_target_collides_and_changes_nothing() {
    let dir = TestDir::new("ld-t5");
    let p = open_managed(&dir);
    let (loc, old) = seed(&p, &dir, 1, 50);
    let t = trash(&p, &loc);
    // The id is free again; a new object takes it.
    let newer = pattern(70, 99);
    let (loc2, _, _) = put_ok(&p, put_req(&dir, 1, &newer, "new"));
    assert_eq!(loc2, loc);
    let r = restore(&p, &t, None);
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(
        read_back(&p, &dir, &loc, "n.tmp"),
        newer,
        "occupant unchanged"
    );
    let listed = trash_list(&p);
    assert_eq!(listed[0].state, TrashItemState::Trashed, "item unchanged");
    assert_eq!(listed[0].payload_hash, Some(sha256(&old)));
    // An explicit alternative target works and never overwrites.
    let alt = pcs_infra_localdisk::locator::Locator::Managed([0x77; 16]).encode();
    assert_eq!(restore(&p, &t, Some(alt.clone())).unwrap().locator, alt);
    assert_eq!(read_back(&p, &dir, &alt, "a.tmp"), old);
    assert_eq!(read_back(&p, &dir, &loc, "n2.tmp"), newer);
}

#[test]
fn t6_t7_purge_needs_confirmation_and_damaged_items_need_the_strongest() {
    // T-6 (compile time): `purge` takes a `PurgeConfirmation`; there is no other purge entry point.
    let dir = TestDir::new("ld-t6");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let (loc, _) = seed(&p, &dir, 1, 10);
    let t = trash(&p, &loc);
    assert_eq!(
        purge(&p, &t, Confirmation::Confirmed),
        Ok(PurgeOutcome::Purged)
    );
    assert!(!item_dir(&root, &t).exists());
    assert_eq!(
        purge(&p, &t, Confirmation::Confirmed),
        Ok(PurgeOutcome::AlreadyAbsent)
    );

    // T-7: a damaged item (journal removed) and a stray file are orphans.
    let (loc2, _) = seed(&p, &dir, 2, 10);
    let t2 = trash(&p, &loc2);
    std::fs::remove_file(item_dir(&root, &t2).join("meta.pcs")).unwrap();
    std::fs::write(root.join(TRASH_DIR).join("stray.bin"), b"?").unwrap();
    let stray = TrashRef(b"stray.bin".to_vec());
    for item in [&t2, &stray] {
        let r = purge(&p, item, Confirmation::Confirmed);
        assert!(matches!(r, Err(ProviderError::Permanent(_))), "{r:?}");
    }
    assert_eq!(trash_list(&p).len(), 2, "nothing removed");
    for item in [&t2, &stray] {
        assert_eq!(
            purge(&p, item, Confirmation::ConfirmedIncludingLastCopy),
            Ok(PurgeOutcome::Purged)
        );
    }
    assert_eq!(trash_entries(&root), Vec::<String>::new());
}

#[test]
fn t9_same_volume_trash_uses_rename_and_never_copies() {
    let dir = TestDir::new("ld-t9");
    let hooks = TestHooks::new();
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let (loc, _) = seed(&p, &dir, 1, 3 * 1024 * 1024);
    let t = trash(&p, &loc);
    assert_eq!(journal(&item_dir(p.root(), &t))["method"], "rename");
    restore(&p, &t, None).unwrap();
    assert_eq!(hooks.hits("ld.move.rename"), 2);
    assert_eq!(hooks.hits("ld.move.write"), 0, "the copy routine never ran");
    assert_eq!(hooks.hits("ld.move.verify"), 0);
}

#[test]
fn t10_cross_volume_trash_copies_verifies_and_restores() {
    let dir = TestDir::new("ld-t10");
    let hooks = TestHooks::new();
    // Both renames (trash and restore) report "not same device".
    hooks.fail_at("ld.move.rename", 1, ErrorKind::CrossesDevices);
    hooks.fail_at("ld.move.rename", 2, ErrorKind::CrossesDevices);
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let (loc, data) = seed(&p, &dir, 1, 3 * 1024 * 1024 + 1);
    let t = trash(&p, &loc);
    let j = journal(&item_dir(p.root(), &t));
    assert_eq!(j["method"], "copy");
    assert_eq!(j["payload_hash"], sha256(&data).to_hex());
    assert!(
        !exists(&p, &loc),
        "original removed after the verified copy"
    );
    assert!(hooks.hits("ld.move.write") > 0 && hooks.hits("ld.move.verify") == 1);
    restore(&p, &t, None).unwrap();
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data);
    assert_eq!(
        hooks.hits("ld.move.verify"),
        2,
        "the restore copy was verified too"
    );
    assert_eq!(trash_entries(p.root()), Vec::<String>::new());
}

/// Reports "not same device" for every rename and corrupts the copy just before verification.
#[derive(Debug)]
struct CorruptCopy {
    trash: PathBuf,
}
impl ChunkHook for CorruptCopy {}
impl IoHooks for CorruptCopy {
    fn inject(&self, point: &'static str) -> Option<std::io::Error> {
        match point {
            "ld.move.rename" => Some(ErrorKind::CrossesDevices.into()),
            "ld.move.verify" => {
                for e in std::fs::read_dir(&self.trash).unwrap() {
                    let part = e.unwrap().path().join("payload.part");
                    if part.exists() {
                        let mut b = std::fs::read(&part).unwrap();
                        b[0] ^= 0xFF;
                        std::fs::write(&part, b).unwrap();
                    }
                }
                None
            }
            _ => None,
        }
    }
}

#[test]
fn t10_copy_hash_mismatch_keeps_the_original_and_removes_the_partial_copy() {
    let dir = TestDir::new("ld-t10b");
    let root = managed_root(&dir);
    drop(open_managed(&dir)); // create the root
    let hooks = Arc::new(CorruptCopy {
        trash: std::fs::canonicalize(&root).unwrap().join(TRASH_DIR),
    });
    let (p, _) = reopen(&root, hooks);
    let (loc, data) = seed(&p, &dir, 1, 100_000);
    let r = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(matches!(r, Err(ProviderError::Permanent(_))), "{r:?}");
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data, "original kept");
    assert_eq!(
        trash_entries(p.root()),
        Vec::<String>::new(),
        "partial removed"
    );
    assert_eq!(
        block_on(p.find_by_marker("m".into(), ctx("f")))
            .unwrap()
            .len(),
        1,
        "sidecar kept"
    );
}

#[test]
fn t12_missing_journal_is_damaged_never_auto_purged_and_needs_an_explicit_target() {
    let dir = TestDir::new("ld-t12");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let (loc, data) = seed(&p, &dir, 1, 1000);
    let t = trash(&p, &loc);
    std::fs::remove_file(item_dir(&root, &t).join("meta.pcs")).unwrap();
    drop(p);
    for _ in 0..2 {
        let (p, report) = reopen(&root, Arc::new(NoHooks));
        assert_eq!(report.trash_notes.len(), 1, "{:?}", report.trash_notes);
        assert!(report.trash_notes[0].contains("damaged"));
        let l = trash_list(&p);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].state, TrashItemState::Damaged);
        assert_eq!(l[0].original_locator, None);
        assert_eq!(l[0].size, Some(1000), "observed size");
    }
    let (p, _) = reopen(&root, Arc::new(NoHooks));
    let r = restore(&p, &t, None);
    assert!(matches!(r, Err(ProviderError::Permanent(_))), "{r:?}");
    restore(&p, &t, Some(loc.clone())).unwrap();
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data);
    // Without the journal the marker is gone: the object comes back as an orphan.
    assert_eq!(
        block_on(p.object_metadata(loc, ctx("m"))).unwrap().marker,
        None
    );
}

#[test]
fn t13_disk_full_during_cross_volume_copy_keeps_the_original() {
    let dir = TestDir::new("ld-t13");
    let hooks = TestHooks::new();
    hooks.fail_at("ld.move.rename", 1, ErrorKind::CrossesDevices);
    hooks.fail_at("ld.move.write", 2, ErrorKind::StorageFull);
    let (p, _) = open_with(&managed_root(&dir), LocalDiskConfig::default(), hooks);
    let (loc, data) = seed(&p, &dir, 1, 3 * 1024 * 1024);
    let r = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(
        matches!(r, Err(ProviderError::InsufficientSpace { .. })),
        "{r:?}"
    );
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data);
    assert_eq!(trash_entries(p.root()), Vec::<String>::new());
    assert_eq!(trash_list(&p), vec![]);
}

#[test]
fn t14_an_existing_trash_slot_collides_and_nothing_moves() {
    let dir = TestDir::new("ld-t14");
    let hooks = TestHooks::new();
    hooks.fail_at("ld.trash.slot", 1, ErrorKind::AlreadyExists);
    let (p, _) = open_with(&managed_root(&dir), LocalDiskConfig::default(), hooks);
    let (loc, data) = seed(&p, &dir, 1, 10);
    let r = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data);
    assert_eq!(trash_entries(p.root()), Vec::<String>::new());
}

#[test]
fn t15_foreign_reserved_folder_is_refused_and_left_unchanged() {
    let mut cases = vec![
        (".pcs-trash", true),
        (".pcs-tmp", true),
        (".pcs-trash", false),
    ];
    if cfg!(any(windows, target_os = "macos")) {
        // Case-insensitive file systems: a differently cased folder is the same name.
        cases.push((".PCS-Trash", true));
    }
    for (name, foreign_is_dir) in cases {
        let dir = TestDir::new("ld-t15");
        if foreign_is_dir {
            dir.write(&format!("{name}/my notes.txt"), b"mine");
        } else {
            dir.write(name, b"a file, not a folder");
        }
        dir.write("photo.jpg", b"jpeg");
        let before = every_file(dir.path());
        let r = LocalDiskProvider::open(
            dir.path(),
            RootKind::UserDirectory,
            LocalDiskConfig::default(),
            Arc::new(NoHooks),
        );
        assert!(
            matches!(r, Err(ProviderError::Permanent(_))),
            "{name}: {r:?}"
        );
        assert_eq!(every_file(dir.path()), before, "{name}: folder unchanged");
        let dirs: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            dirs.len(),
            2,
            "{name}: no reserved folder created: {dirs:?}"
        );
    }
}

#[test]
fn t16_listings_never_show_reserved_directories() {
    let dir = TestDir::new("ld-t16");
    let p = open_managed(&dir);
    let (a, _) = seed(&p, &dir, 1, 10);
    let (b, _) = seed(&p, &dir, 2, 10);
    let t = trash(&p, &b);
    let listed: Vec<_> = list_all(&p, 1).into_iter().map(|m| m.locator).collect();
    assert_eq!(
        listed,
        vec![a],
        "trashed objects and reserved files are not objects"
    );
    let items = trash_list(&p);
    assert_eq!(
        items.len(),
        1,
        "ownership file and README are not trash items"
    );
    assert_eq!(items[0].trash, t);
}

#[test]
fn trash_of_a_missing_object_and_bad_references() {
    let dir = TestDir::new("ld-tmiss");
    let p = open_managed(&dir);
    let missing = pcs_infra_localdisk::locator::Locator::Managed([9; 16]).encode();
    assert_eq!(
        block_on(p.trash(missing, ctx("t"))),
        Err(ProviderError::NotFound)
    );
    for bad in [&b"../x"[..], b"PCS-RESERVED.pcs", b"a/b"] {
        let t = TrashRef(bad.to_vec());
        assert!(restore(&p, &t, None).is_err());
        assert!(purge(&p, &t, Confirmation::ConfirmedIncludingLastCopy).is_err());
    }
    assert_eq!(
        purge(
            &p,
            &TrashRef(b"nothing-here".to_vec()),
            Confirmation::Confirmed
        ),
        Ok(PurgeOutcome::AlreadyAbsent)
    );
}

// ---- M2.4 review items 1 and 2: trash ids and root identity ----

#[test]
fn trash_ids_are_random_operation_ids_and_never_reused() {
    let dir = TestDir::new("ld-tid");
    let p = open_managed(&dir);
    let (loc, _) = seed(&p, &dir, 1, 10);
    let mut seen = Vec::new();
    for _ in 0..5 {
        let t = trash(&p, &loc);
        let name = std::str::from_utf8(&t.0).unwrap().to_string();
        assert_eq!(name.len(), 33, "{name}");
        assert!(name.starts_with('t') && name[1..].chars().all(|c| c.is_ascii_hexdigit()));
        assert!(
            !name.contains(&hex_id(&loc)),
            "the id does not encode the object"
        );
        assert!(!seen.contains(&t), "a new id per trash operation");
        // The creation time is kept separately.
        assert!(
            journal(&item_dir(p.root(), &t))["trashed_at"]
                .parse::<i64>()
                .unwrap()
                > 0
        );
        restore(&p, &t, None).unwrap();
        seen.push(t);
    }
    for old in &seen {
        assert_eq!(
            restore(&p, old, None),
            Err(ProviderError::NotFound),
            "stale refs name nothing"
        );
    }
}

fn hex_id(loc: &ProviderLocator) -> String {
    match pcs_infra_localdisk::locator::Locator::decode(loc).unwrap() {
        pcs_infra_localdisk::locator::Locator::Managed(id) => {
            pcs_infra_localdisk::locator::hex(&id)
        }
        other => panic!("{other:?}"),
    }
}

fn marker_root_id(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines()
        .find_map(|l| l.strip_prefix("root_id="))
        .unwrap()
        .to_string()
}

#[test]
fn root_identity_is_stable_and_shared_by_all_markers() {
    let dir = TestDir::new("ld-rootid");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let id = pcs_infra_localdisk::locator::hex(&p.root_id());
    drop(p);
    assert_eq!(marker_root_id(&root.join("PCS-ROOT.pcs")), id);
    assert_eq!(marker_root_id(&root.join(".pcs-tmp/PCS-RESERVED.pcs")), id);
    assert_eq!(
        marker_root_id(&root.join(TRASH_DIR).join("PCS-RESERVED.pcs")),
        id
    );
    let (p, _) = reopen(&root, Arc::new(NoHooks));
    assert_eq!(
        pcs_infra_localdisk::locator::hex(&p.root_id()),
        id,
        "stable"
    );
    let (loc, _) = seed(&p, &dir, 1, 10);
    let t = trash(&p, &loc);
    assert_eq!(journal(&item_dir(&root, &t))["root_id"], id);

    // A different root has a different id.
    let other = TestDir::new("ld-rootid2");
    assert_ne!(open_managed(&other).root_id(), p.root_id());
}

#[test]
fn mixed_root_identities_are_refused_and_nothing_changes() {
    let a = TestDir::new("ld-mix-a");
    let b = TestDir::new("ld-mix-b");
    drop(open_managed(&a));
    drop(open_managed(&b));
    let (ra, rb) = (managed_root(&a), managed_root(&b));
    // Replace B's trash ownership file with A's: the folders now claim different roots.
    let a_marker = std::fs::read(ra.join(TRASH_DIR).join("PCS-RESERVED.pcs")).unwrap();
    std::fs::write(rb.join(TRASH_DIR).join("PCS-RESERVED.pcs"), &a_marker).unwrap();
    let before = every_file(&rb);
    let r = LocalDiskProvider::open(
        &rb,
        RootKind::Managed,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    );
    assert!(matches!(r, Err(ProviderError::Permanent(_))), "{r:?}");
    assert_eq!(every_file(&rb), before);
}

#[test]
fn nested_roots_are_refused() {
    let dir = TestDir::new("ld-nest");
    let p = open_managed(&dir);
    let inner = p.root().join("objects");
    drop(p);
    for kind in [RootKind::Managed, RootKind::UserDirectory] {
        let r =
            LocalDiskProvider::open(&inner, kind, LocalDiskConfig::default(), Arc::new(NoHooks));
        assert!(
            matches!(r, Err(ProviderError::Permanent(_))),
            "{kind:?}: {r:?}"
        );
    }
    // A user directory inside another user directory root.
    let user = TestDir::new("ld-nest-user");
    user.write("sub/a.txt", b"a");
    drop(
        LocalDiskProvider::open(
            user.path(),
            RootKind::UserDirectory,
            LocalDiskConfig::default(),
            Arc::new(NoHooks),
        )
        .unwrap(),
    );
    let r = LocalDiskProvider::open(
        &user.path().join("sub"),
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    );
    assert!(matches!(r, Err(ProviderError::Permanent(_))), "{r:?}");
    assert!(
        !user.path().join("sub").join(TRASH_DIR).exists(),
        "nothing created"
    );
}

#[test]
fn a_trash_item_copied_from_another_root_is_never_acted_on() {
    let a = TestDir::new("ld-foreign-a");
    let b = TestDir::new("ld-foreign-b");
    let pa = open_managed(&a);
    let (loc, _) = seed(&pa, &a, 1, 10);
    let t = trash(&pa, &loc);
    // Put B's id into a crashed-looking journal state to show recovery leaves it alone.
    let pb = open_managed(&b);
    let rb = pb.root().to_path_buf();
    drop(pb);
    let src = item_dir(pa.root(), &t);
    let dst = item_dir(&rb, &t);
    std::fs::create_dir(&dst).unwrap();
    for f in ["meta.pcs", "payload"] {
        std::fs::copy(src.join(f), dst.join(f)).unwrap();
    }
    let text = std::fs::read_to_string(dst.join("meta.pcs")).unwrap();
    std::fs::write(
        dst.join("meta.pcs"),
        text.replace("state=TRASHED", "state=PURGING"),
    )
    .unwrap();
    let before = every_file(&rb);
    let (pb, report) = reopen(&rb, Arc::new(NoHooks));
    assert!(report.trash_notes[0].contains("another root"), "{report:?}");
    assert_eq!(every_file(&rb), before, "recovery did not purge it");
    let items = trash_list(&pb);
    assert_eq!(items[0].state, TrashItemState::Damaged);
    assert!(restore(&pb, &t, None).is_err(), "needs an explicit target");
}

// ---- T-11 / AT-8: interrupted operations and recovery (local-disk-provider.md section 5.5) ----

#[test]
fn t11_interrupted_trash_rename_method() {
    for (point, completed) in [
        ("ld.trash.after_prepare", false),
        ("ld.trash.after_move", true),
        ("ld.trash.after_commit", true),
    ] {
        let dir = TestDir::new("ld-t11a");
        let root = managed_root(&dir);
        let p = open_managed(&dir);
        let (loc, data) = seed(&p, &dir, 1, 5000);
        let r = block_on(p.trash(loc.clone(), crash(point)));
        assert_eq!(r, Err(ProviderError::SimulatedCrash(point)));
        drop(p);
        let (p, report) = reopen(&root, Arc::new(NoHooks));
        if completed {
            assert!(!exists(&p, &loc), "{point}");
            let items = trash_list(&p);
            assert_eq!(items.len(), 1, "{point}");
            assert_eq!(items[0].state, TrashItemState::Trashed, "{point}");
            assert_eq!(
                object_files(&root),
                Vec::<String>::new(),
                "{point}: no stale sidecar"
            );
            restore(&p, &items[0].trash, None).unwrap();
        } else {
            assert_eq!(trash_entries(&root), Vec::<String>::new(), "{point}");
            assert!(report.trash_notes[0].contains("rolled back"), "{report:?}");
        }
        assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data, "{point}");
        assert_eq!(
            block_on(p.find_by_marker("m".into(), ctx("f")))
                .unwrap()
                .len(),
            1,
            "{point}: marker intact"
        );
    }
}

#[test]
fn t11_interrupted_trash_copy_method() {
    for (point, completed) in [
        ("ld.move.after_part_write", false),
        ("ld.move.after_copy", true),
    ] {
        let dir = TestDir::new("ld-t11b");
        let root = managed_root(&dir);
        let hooks = TestHooks::new();
        hooks.fail_at("ld.move.rename", 1, ErrorKind::CrossesDevices);
        let (p, _) = open_with(&root, LocalDiskConfig::default(), hooks);
        let (loc, data) = seed(&p, &dir, 1, 2 * 1024 * 1024);
        let r = block_on(p.trash(loc.clone(), crash(point)));
        assert_eq!(r, Err(ProviderError::SimulatedCrash(point)));
        drop(p);
        let (p, report) = reopen(&root, Arc::new(NoHooks));
        assert_eq!(report.trash_notes.len(), 1, "{point}: {report:?}");
        if completed {
            // Both copies existed and were equal: original removed, item trashed.
            assert!(!exists(&p, &loc), "{point}");
            assert_eq!(trash_list(&p)[0].state, TrashItemState::Trashed);
            let t = trash_list(&p)[0].trash.clone();
            restore(&p, &t, None).unwrap();
        } else {
            assert_eq!(trash_entries(&root), Vec::<String>::new(), "{point}");
        }
        assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data, "{point}");
    }
}

#[test]
fn t11_copies_that_differ_after_a_crash_are_kept_and_marked_damaged() {
    let dir = TestDir::new("ld-t11c");
    let root = managed_root(&dir);
    let hooks = TestHooks::new();
    hooks.fail_at("ld.move.rename", 1, ErrorKind::CrossesDevices);
    let (p, _) = open_with(&root, LocalDiskConfig::default(), hooks);
    let (loc, data) = seed(&p, &dir, 1, 4000);
    let point = "ld.move.after_copy";
    assert_eq!(
        block_on(p.trash(loc.clone(), crash(point))),
        Err(ProviderError::SimulatedCrash(point))
    );
    drop(p);
    let item = std::fs::read_dir(root.join(TRASH_DIR))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.is_dir())
        .unwrap();
    std::fs::write(item.join("payload"), b"tampered").unwrap();
    let (p, report) = reopen(&root, Arc::new(NoHooks));
    assert!(report.trash_notes[0].contains("damaged"), "{report:?}");
    assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data, "original kept");
    let items = trash_list(&p);
    assert_eq!(items[0].state, TrashItemState::Damaged);
    assert_eq!(
        std::fs::read(item.join("payload")).unwrap(),
        b"tampered",
        "kept"
    );
    let r = purge(&p, &items[0].trash, Confirmation::Confirmed);
    assert!(r.is_err(), "damaged needs the strongest confirmation");
}

#[test]
fn t11_original_and_payload_both_missing_is_damaged() {
    let dir = TestDir::new("ld-t11d");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let (loc, _) = seed(&p, &dir, 1, 10);
    let point = "ld.trash.after_prepare";
    assert_eq!(
        block_on(p.trash(loc.clone(), crash(point))),
        Err(ProviderError::SimulatedCrash(point))
    );
    drop(p);
    std::fs::remove_file(object_path(&root, &loc)).unwrap();
    let (p, report) = reopen(&root, Arc::new(NoHooks));
    assert!(report.trash_notes[0].contains("both missing"), "{report:?}");
    assert_eq!(trash_list(&p)[0].state, TrashItemState::Damaged);
}

#[test]
fn t11_interrupted_restore() {
    for (point, finished) in [
        ("ld.restore.after_journal", false),
        ("ld.restore.after_sidecar", false),
        ("ld.restore.after_move", true),
        ("ld.restore.after_restored", true),
    ] {
        let dir = TestDir::new("ld-t11e");
        let root = managed_root(&dir);
        let p = open_managed(&dir);
        let (loc, data) = seed(&p, &dir, 1, 3000);
        let t = trash(&p, &loc);
        let r = block_on(p.restore(
            RestoreRequest {
                trash: t.clone(),
                alternative: None,
            },
            crash(point),
        ));
        assert_eq!(r, Err(ProviderError::SimulatedCrash(point)));
        drop(p);
        let (p, report) = reopen(&root, Arc::new(NoHooks));
        assert_eq!(report.trash_notes.len(), 1, "{point}: {report:?}");
        if finished {
            assert_eq!(trash_entries(&root), Vec::<String>::new(), "{point}");
        } else {
            assert!(report.trash_notes[0].contains("rolled back"), "{point}");
            assert!(!exists(&p, &loc), "{point}");
            assert_eq!(
                report.removed_uncommitted_sidecars,
                usize::from(point == "ld.restore.after_sidecar"),
                "{point}: the rebuilt sidecar is removed with the rollback"
            );
            assert_eq!(trash_list(&p)[0].state, TrashItemState::Trashed, "{point}");
            restore(&p, &t, None).unwrap();
        }
        assert_eq!(read_back(&p, &dir, &loc, "b.tmp"), data, "{point}");
        assert_eq!(
            block_on(p.object_metadata(loc, ctx("m")))
                .unwrap()
                .marker
                .as_deref(),
            Some("m"),
            "{point}"
        );
    }
}

#[test]
fn t11_interrupted_purge_finishes() {
    let dir = TestDir::new("ld-t11f");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let (loc, _) = seed(&p, &dir, 1, 10);
    let t = trash(&p, &loc);
    let point = "ld.purge.after_journal";
    let r = block_on(p.purge(
        PurgeConfirmation {
            trash: t,
            confirmed: Confirmation::Confirmed,
        },
        crash(point),
    ));
    assert_eq!(r, Err(ProviderError::SimulatedCrash(point)));
    drop(p);
    let (p, report) = reopen(&root, Arc::new(NoHooks));
    assert!(report.trash_notes[0].contains("purge"), "{report:?}");
    assert_eq!(trash_list(&p), vec![]);
    assert_eq!(trash_entries(&root), Vec::<String>::new());
}

#[test]
fn t11_unfinished_slot_without_journal_is_removed_but_a_payload_is_kept() {
    let dir = TestDir::new("ld-t11g");
    let root = managed_root(&dir);
    drop(open_managed(&dir));
    let trash_root = root.join(TRASH_DIR);
    std::fs::create_dir(trash_root.join("slot-1")).unwrap();
    std::fs::write(
        trash_root.join("slot-1").join("meta.pcs.part"),
        b"pcs-meta 1\n",
    )
    .unwrap();
    std::fs::create_dir(trash_root.join("slot-2")).unwrap();
    std::fs::write(trash_root.join("slot-2").join("payload"), b"bytes").unwrap();
    let (p, report) = reopen(&root, Arc::new(NoHooks));
    assert_eq!(report.trash_notes.len(), 2, "{report:?}");
    assert_eq!(trash_entries(&root), vec!["slot-2".to_string()]);
    let items = trash_list(&p);
    assert_eq!(items[0].state, TrashItemState::Damaged);
    assert_eq!(items[0].size, Some(5));
}
