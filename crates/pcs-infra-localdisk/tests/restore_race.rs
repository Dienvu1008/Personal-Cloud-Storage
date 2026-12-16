//! M2.6a: restore and trash moves never replace an existing destination, even when another process
//! creates it between the existence check and the commit step. The "other process" is a test hook
//! that creates the destination at a named point, so every interleaving is deterministic.
mod common;

use common::*;
use pcs_domain::delete::Confirmation;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::AssetId;
use pcs_infra_localdisk::locator::Locator;
use pcs_infra_localdisk::provider::TRASH_DIR;
use pcs_infra_localdisk::{
    ChunkHook, IoHooks, LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind,
};
use pcs_ports::*;
use pcs_testkit::{block_on, ScriptedFailpoints, TestDir};
use std::collections::BTreeMap;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Race = Option<(&'static str, PathBuf, Vec<u8>)>;

#[derive(Debug, Default)]
struct Hooks {
    race: Mutex<Race>,
    fail: Mutex<Option<&'static str>>,
    cross: AtomicBool,
}

impl Hooks {
    /// At `point`, "another process" creates `path` with `bytes` (create-new, like a real writer).
    fn arm_race(&self, point: &'static str, path: PathBuf, bytes: &[u8]) {
        *self.race.lock().unwrap() = Some((point, path, bytes.to_vec()));
    }
    fn fail_once(&self, point: &'static str) {
        *self.fail.lock().unwrap() = Some(point);
    }
    fn cross_volume(&self, on: bool) {
        self.cross.store(on, Ordering::SeqCst);
    }
}

impl ChunkHook for Hooks {}
impl IoHooks for Hooks {
    fn inject(&self, point: &'static str) -> Option<std::io::Error> {
        let fire = {
            let mut g = self.race.lock().unwrap();
            if g.as_ref().is_some_and(|(p, _, _)| *p == point) {
                g.take()
            } else {
                None
            }
        };
        if let Some((_, path, bytes)) = fire {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap();
            f.write_all(&bytes).unwrap();
            f.sync_all().unwrap();
        }
        {
            let mut g = self.fail.lock().unwrap();
            if *g == Some(point) {
                *g = None;
                return Some(std::io::Error::other("injected failure"));
            }
        }
        (point == "ld.move.rename" && self.cross.load(Ordering::SeqCst))
            .then(|| ErrorKind::CrossesDevices.into())
    }
}

fn hints() -> ObjectHints {
    ObjectHints {
        asset_id: AssetId::from_bytes([0xA5; 16]),
        asset_version: 3,
        name: "photo.jpg".into(),
    }
}

fn managed(dir: &TestDir) -> (LocalDiskProvider, Arc<Hooks>) {
    let hooks = Arc::new(Hooks::default());
    let (p, _) = open_with(
        &managed_root(dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    (p, hooks)
}

fn user_dir(dir: &TestDir) -> (LocalDiskProvider, Arc<Hooks>) {
    let hooks = Arc::new(Hooks::default());
    let (p, _) = LocalDiskProvider::open(
        dir.path(),
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        hooks.clone(),
    )
    .unwrap();
    (p, hooks)
}

fn seed(p: &LocalDiskProvider, dir: &TestDir, n: u8, len: usize) -> (ProviderLocator, Vec<u8>) {
    let data = pattern(len, n);
    let mut req = put_req(dir, n, &data, "m");
    req.hints = Some(hints());
    (put_ok(p, req).0, data)
}

fn trash(p: &LocalDiskProvider, loc: &ProviderLocator) -> TrashRef {
    block_on(p.trash(loc.clone(), ctx("trash"))).unwrap().trash
}

fn restore(
    p: &LocalDiskProvider,
    t: &TrashRef,
    alt: Option<ProviderLocator>,
) -> PResult<RestoreOutcome> {
    block_on(p.restore(
        RestoreRequest {
            trash: t.clone(),
            alternative: alt,
        },
        ctx("restore"),
    ))
}

fn restore_with(p: &LocalDiskProvider, t: &TrashRef, c: OpContext) -> PResult<RestoreOutcome> {
    block_on(p.restore(
        RestoreRequest {
            trash: t.clone(),
            alternative: None,
        },
        c,
    ))
}

fn crash(point: &'static str) -> OpContext {
    ctx("crash").with_failpoints(Arc::new(ScriptedFailpoints::crash_at(&[point])))
}

fn item_dir(root: &Path, t: &TrashRef) -> PathBuf {
    root.join(TRASH_DIR)
        .join(std::str::from_utf8(&t.0).unwrap())
}

fn journal(dir: &Path) -> BTreeMap<String, String> {
    let text = std::fs::read_to_string(dir.join("meta.pcs")).unwrap();
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// The trash item is still complete and restorable under the same reference.
fn assert_item_recoverable(p: &LocalDiskProvider, t: &TrashRef, data: &[u8]) {
    let items = block_on(p.list_trash(ctx("lt"))).unwrap();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].trash, *t, "same reference");
    assert_eq!(items[0].state, TrashItemState::Trashed);
    assert_eq!(items[0].size, Some(data.len() as u64));
    let dir = item_dir(p.root(), t);
    let j = journal(&dir);
    assert_eq!(j["state"], "TRASHED", "journal rolled back");
    assert!(!j.contains_key("restore_target"), "{j:?}");
    assert_eq!(
        std::fs::read(dir.join("payload")).unwrap(),
        data,
        "payload intact"
    );
}

#[test]
fn race_managed_restore_never_overwrites_and_the_item_stays_recoverable() {
    let dir = TestDir::new("ld-race-m");
    let (p, hooks) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 1, 300_000);
    let t = trash(&p, &loc);
    let target = object_path(p.root(), &loc);
    // The check passes (the target is free), then another process creates it before the commit.
    hooks.arm_race("ld.move.rename", target.clone(), b"FOREIGN CONTENT");

    let r = restore(&p, &t, None);
    assert!(
        matches!(r, Err(ProviderError::Collision(_))),
        "structured conflict, got {r:?}"
    );
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"FOREIGN CONTENT",
        "the other process's file is unchanged"
    );
    assert!(
        !target.with_extension("meta.pcs").exists(),
        "the rebuilt sidecar was undone"
    );
    assert_eq!(
        names_in(target.parent().unwrap()),
        vec![target.file_name().unwrap().to_string_lossy().into_owned()],
        "no leftovers beside it"
    );
    assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new());
    assert_item_recoverable(&p, &t, &data);

    // A restart finds nothing to repair.
    let root = p.root().to_path_buf();
    drop(p);
    let (p, report) = open_with(&root, LocalDiskConfig::default(), Arc::new(NoHooks));
    assert!(report.trash_notes.is_empty(), "{:?}", report.trash_notes);
    assert_item_recoverable(&p, &t, &data);

    // Once the other process's file is gone, the same reference restores everything.
    std::fs::remove_file(&target).unwrap();
    assert_eq!(restore(&p, &t, None).unwrap().locator, loc);
    let temp = dir.path().join("back.tmp");
    get_to(&p, &loc, &temp).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), data);
    let m = block_on(p.object_metadata(loc, ctx("m"))).unwrap();
    assert_eq!((m.marker.as_deref(), m.hints), (Some("m"), Some(hints())));
}

#[test]
fn race_user_directory_restore_never_overwrites_and_an_alternative_target_works() {
    let dir = TestDir::new("ld-race-u");
    let data = pattern(50_000, 4);
    dir.write("docs/a.txt", &data);
    let (p, hooks) = user_dir(&dir);
    let loc = Locator::UserFile("docs/a.txt".into()).encode();
    let t = trash(&p, &loc);
    let target = p.root().join("docs").join("a.txt");
    hooks.arm_race(
        "ld.move.rename",
        target.clone(),
        b"the user saved a new a.txt meanwhile",
    );

    let r = restore(&p, &t, None);
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"the user saved a new a.txt meanwhile"
    );
    assert_eq!(
        names_in(&p.root().join("docs")),
        vec!["a.txt".to_string()],
        "nothing else was created"
    );
    assert_item_recoverable(&p, &t, &data);

    // Never overwrites the new file, and the old content comes back beside it.
    let alt = Locator::UserFile("docs/a (restored).txt".into()).encode();
    assert_eq!(restore(&p, &t, Some(alt.clone())).unwrap().locator, alt);
    assert_eq!(
        std::fs::read(p.root().join("docs").join("a (restored).txt")).unwrap(),
        data
    );
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"the user saved a new a.txt meanwhile"
    );
    assert!(block_on(p.list_trash(ctx("lt"))).unwrap().is_empty());
}

#[test]
fn race_cross_volume_restore_removes_the_partial_copy_and_keeps_the_foreign_file() {
    let dir = TestDir::new("ld-race-c");
    let (p, hooks) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 2, 2 * 1024 * 1024 + 11);
    let t = trash(&p, &loc);
    let target = object_path(p.root(), &loc);
    hooks.cross_volume(true); // simulated "not same device" for the restore
                              // Race after the copy was written, before it is published.
    hooks.arm_race("ld.move.verify", target.clone(), b"FOREIGN");

    let r = restore(&p, &t, None);
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(std::fs::read(&target).unwrap(), b"FOREIGN");
    assert_eq!(
        names_in(target.parent().unwrap()).len(),
        1,
        "no .pcs-part left beside the target"
    );
    assert_item_recoverable(&p, &t, &data);

    std::fs::remove_file(&target).unwrap();
    restore(&p, &t, None).unwrap();
    let temp = dir.path().join("back.tmp");
    get_to(&p, &loc, &temp).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), data);
    assert_eq!(
        names_in(target.parent().unwrap()).len(),
        2,
        "object and sidecar only"
    );
}

#[test]
fn sidecar_race_never_replaces_a_foreign_sidecar() {
    let dir = TestDir::new("ld-race-s");
    let (p, hooks) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 3, 1000);
    let t = trash(&p, &loc);
    let target = object_path(p.root(), &loc);
    let sidecar = target.with_extension("meta.pcs");
    hooks.arm_race("ld.sidecar.publish", sidecar.clone(), b"foreign sidecar");

    let r = restore(&p, &t, None);
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(
        std::fs::read(&sidecar).unwrap(),
        b"foreign sidecar",
        "unchanged"
    );
    assert!(
        !target.exists(),
        "the object was not restored under someone else's sidecar"
    );
    assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new());
    assert_item_recoverable(&p, &t, &data);

    std::fs::remove_file(&sidecar).unwrap();
    restore(&p, &t, None).unwrap();
    let m = block_on(p.object_metadata(loc, ctx("m"))).unwrap();
    assert_eq!(m.marker.as_deref(), Some("m"));
}

#[test]
fn a_failed_source_removal_undoes_the_publication() {
    // Restore: the target was published (hard link) but the payload cannot be removed.
    let dir = TestDir::new("ld-undo-r");
    let (p, hooks) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 4, 2000);
    let t = trash(&p, &loc);
    let target = object_path(p.root(), &loc);
    hooks.fail_once("ld.move.remove_source");
    let r = restore(&p, &t, None);
    assert!(matches!(r, Err(ProviderError::Io(_))), "{r:?}");
    assert!(!target.exists(), "our own published copy was removed again");
    assert!(!target.with_extension("meta.pcs").exists());
    assert_item_recoverable(&p, &t, &data);
    restore(&p, &t, None).unwrap();

    // Trash: the payload was published but the original cannot be removed.
    let dir = TestDir::new("ld-undo-t");
    let (p, hooks) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 5, 2000);
    hooks.fail_once("ld.move.remove_source");
    let r = block_on(p.trash(loc.clone(), ctx("t")));
    assert!(matches!(r, Err(ProviderError::Io(_))), "{r:?}");
    let temp = dir.path().join("b.tmp");
    get_to(&p, &loc, &temp).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), data, "original untouched");
    assert!(block_on(p.list_trash(ctx("lt"))).unwrap().is_empty());
    assert_eq!(
        block_on(p.find_by_marker("m".into(), ctx("f")))
            .unwrap()
            .len(),
        1,
        "sidecar kept"
    );
    assert!(
        std::fs::read_dir(p.root().join(TRASH_DIR)).unwrap().count() == 2,
        "only the ownership file and README remain"
    );
}

#[test]
fn crash_between_publication_and_source_removal_is_recovered() {
    // Trash: payload and original both exist (two links to the same data).
    let dir = TestDir::new("ld-crash-t");
    let (p, _) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 6, 5000);
    let r = block_on(p.trash(loc.clone(), crash("ld.move.after_link")));
    assert_eq!(r, Err(ProviderError::SimulatedCrash("ld.move.after_link")));
    let root = p.root().to_path_buf();
    drop(p);
    let (p, report) = open_with(&root, LocalDiskConfig::default(), Arc::new(NoHooks));
    assert_eq!(report.trash_notes.len(), 1, "{report:?}");
    assert!(
        report.trash_notes[0].contains("completed interrupted trash"),
        "{report:?}"
    );
    let items = block_on(p.list_trash(ctx("lt"))).unwrap();
    assert_eq!(items[0].state, TrashItemState::Trashed);
    assert!(!object_path(&root, &loc).exists());
    restore(&p, &items[0].trash, None).unwrap();
    let temp = dir.path().join("b.tmp");
    get_to(&p, &loc, &temp).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), data);

    // Restore: target and payload both exist.
    let dir = TestDir::new("ld-crash-r");
    let (p, _) = managed(&dir);
    let (loc, data) = seed(&p, &dir, 7, 5000);
    let t = trash(&p, &loc);
    let r = restore_with(&p, &t, crash("ld.move.after_link"));
    assert_eq!(r, Err(ProviderError::SimulatedCrash("ld.move.after_link")));
    let root = p.root().to_path_buf();
    drop(p);
    let (p, report) = open_with(&root, LocalDiskConfig::default(), Arc::new(NoHooks));
    assert_eq!(report.trash_notes.len(), 1, "{report:?}");
    assert!(
        report.trash_notes[0].contains("finished interrupted restore"),
        "{report:?}"
    );
    assert!(block_on(p.list_trash(ctx("lt"))).unwrap().is_empty());
    let temp = dir.path().join("b.tmp");
    get_to(&p, &loc, &temp).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), data);
    assert_eq!(
        block_on(p.object_metadata(loc, ctx("m")))
            .unwrap()
            .marker
            .as_deref(),
        Some("m")
    );
}

#[test]
fn purge_and_confirmation_rules_are_unchanged_after_the_move_change() {
    let dir = TestDir::new("ld-race-p");
    let (p, _) = managed(&dir);
    let (loc, _) = seed(&p, &dir, 8, 10);
    let t = trash(&p, &loc);
    let r = block_on(p.purge(
        PurgeConfirmation {
            trash: t,
            confirmed: Confirmation::Confirmed,
        },
        ctx("p"),
    ));
    assert_eq!(r, Ok(PurgeOutcome::Purged));
}
