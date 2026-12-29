//! Delete planning, logical delete and restore, physical trash, restore and purge, and crash
//! recovery (M3.2): DX-1 to DX-10, on a real SQLite catalog and real Local Disk managed roots.
mod common;

use common::*;
use pcs_application::catalog::{create_entry, create_folder, CatalogDeps, CatalogError};
use pcs_application::delete::*;
use pcs_application::locks::ItemLocks;
use pcs_application::physical::*;
use pcs_domain::delete::{Confirmation, DeleteScope};
use pcs_domain::enums::*;
use pcs_domain::storage::{ProviderLocator, StorageObject};
use pcs_domain::{AccountId, AssetId, EntryId, ProviderId, Sha256Digest, StorageObjectId};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, RootKind};
use pcs_ports::*;
use pcs_testkit::*;
use std::path::PathBuf;
use std::sync::Arc;

struct ProviderRoot {
    id: ProviderId,
    provider: Arc<LocalDiskProvider>,
    root: PathBuf,
    hook: Arc<RaceHook>,
}

struct World {
    // Fields drop in order: providers and the catalog close their files before the folders go.
    roots: Vec<ProviderRoot>,
    registry: MapRegistry,
    locks: ItemLocks,
    cat: CatEnv,
    work: TestDir,
}

fn open_root(root: &std::path::Path, hook: &Arc<RaceHook>) -> Arc<LocalDiskProvider> {
    let (p, _) = LocalDiskProvider::open(
        root,
        RootKind::Managed,
        LocalDiskConfig::default(),
        hook.clone(),
    )
    .unwrap();
    Arc::new(p)
}

fn world() -> World {
    let cat = cat_env();
    let work = TestDir::new("pcs-it-del");
    let registry = MapRegistry::new();
    let hook = Arc::new(RaceHook::default());
    let root = work.path().join("root0");
    let provider = open_root(&root, &hook);
    registry.add(cat.provider, provider.clone());
    let roots = vec![ProviderRoot {
        id: cat.provider,
        provider,
        root,
        hook,
    }];
    World {
        roots,
        registry,
        locks: ItemLocks::new(),
        cat,
        work,
    }
}

fn add_provider(w: &mut World) -> usize {
    let n = u8::try_from(w.roots.len()).unwrap();
    let pid = ProviderId::from_bytes(id(0xA2, n));
    with_write(&w.cat.store, |r| {
        insert_provider_row(r, w.cat.owner, AccountId::from_bytes(id(0xA1, n)), pid)
    })
    .unwrap();
    let hook = Arc::new(RaceHook::default());
    let root = w.work.path().join(format!("root{n}"));
    let provider = open_root(&root, &hook);
    w.registry.add(pid, provider.clone());
    w.roots.push(ProviderRoot {
        id: pid,
        provider,
        root,
        hook,
    });
    w.roots.len() - 1
}

impl World {
    fn deps(&self) -> DeleteDeps<'_> {
        DeleteDeps {
            store: &self.cat.store,
            clock: &self.cat.clock,
            ids: &self.cat.ids,
            providers: &self.registry,
            locks: &self.locks,
        }
    }
    fn cdeps(&self) -> CatalogDeps<'_> {
        self.cat.deps()
    }
    /// Stores `bytes` through provider `which` and records a verified catalog object for `asset`.
    fn put_object(&self, which: usize, asset: AssetId, n: u8, bytes: &[u8]) -> StorageObjectId {
        let pr = &self.roots[which];
        let oid = StorageObjectId::from_bytes(id(0xE0, n));
        let src = self.work.write(&format!("src-{n}.bin"), bytes);
        let marker = format!("dx-{n}");
        let out = block_on(pr.provider.put(
            PutRequest {
                object_id: oid,
                source_path: src,
                expected_size: bytes.len() as u64,
                marker: marker.clone(),
                hints: None,
                resume: None,
            },
            OpContext::new("put", "put"),
        ))
        .unwrap();
        let PutOutcome::Stored {
            locator,
            stored_size,
            payload_hash,
        } = out
        else {
            panic!("{out:?}")
        };
        let mut o =
            StorageObject::new_pending(oid, asset, 1, pr.id, payload_hash, stored_size, marker, 1);
        o.mark_stored(locator, stored_size, payload_hash, 1)
            .unwrap();
        o.record_verification(Verification::VerifiedHash, 1)
            .unwrap();
        with_write(&self.cat.store, |r| r.insert_object(&o)).unwrap();
        oid
    }
    fn state(&self, o: StorageObjectId) -> ObjectState {
        self.cat.object(o).state
    }
    fn entry(&self, e: EntryId) -> pcs_domain::catalog::FileEntry {
        with_read(&self.cat.store, |r| r.get_entry(e))
            .unwrap()
            .unwrap()
    }
    fn trash_items(&self, which: usize) -> Vec<TrashItem> {
        block_on(
            self.roots[which]
                .provider
                .list_trash(OpContext::new("lt", "lt")),
        )
        .unwrap()
    }
    fn read_back(&self, which: usize, o: StorageObjectId, name: &str) -> Vec<u8> {
        let loc = self.cat.object(o).locator.unwrap();
        let temp = self.work.path().join(name);
        block_on(self.roots[which].provider.get(
            GetRequest {
                locator: loc,
                temp_path: temp.clone(),
                resume: None,
            },
            OpContext::new("g", "g"),
        ))
        .unwrap();
        std::fs::read(temp).unwrap()
    }
}

fn ctx() -> OpContext {
    OpContext::new("op", "op")
}

fn crash_ctx(point: &'static str) -> OpContext {
    ctx().with_failpoints(Arc::new(ScriptedFailpoints::crash_at(&[point])))
}

fn bytes(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| ((i % 251) as u8).wrapping_add(seed))
        .collect()
}

fn add_entry(w: &World, asset: AssetId, name: &str) -> pcs_domain::catalog::FileEntry {
    create_entry(
        &w.cdeps(),
        w.cat.owner,
        asset,
        w.cat.root,
        name,
        EntryKind::Primary,
    )
    .unwrap()
}

// ------------------------------------------------------------------ DX-1, DX-9: logical delete

#[test]
fn dx1_t1_trashing_an_entry_makes_no_provider_call_and_keeps_every_object() {
    let w = world();
    // A recording provider is registered for the object's provider: any call would show up.
    let spy = Arc::new(FakeProvider::new());
    w.registry.add(w.cat.provider, spy.clone());
    let asset = w.cat.add_asset("a.bin", 1);
    let primary = add_entry(&w, asset, "a.txt");
    let reference = pcs_application::catalog::create_reference(
        &w.cdeps(),
        primary.entry_id,
        w.cat.root,
        Some("a (ref).txt"),
    )
    .unwrap();
    let before = w.cat.snapshot();

    trash_entry(&w.cdeps(), primary.entry_id).unwrap();
    let plan = plan_delete(&w.cat.store, DeleteScope::RemoveEntry(reference.entry_id)).unwrap();
    let report = block_on(execute_delete(
        &w.deps(),
        &plan,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    assert_eq!((report.entries_trashed, report.objects_trashed), (1, 0));

    assert_eq!(spy.calls(), Vec::<&str>::new(), "no provider call (T-1)");
    let after = w.cat.snapshot();
    assert_eq!(
        after.storage_objects, before.storage_objects,
        "the physical copy is untouched"
    );
    assert_eq!(after.assets, before.assets, "the asset stays as it was");
    assert_eq!(w.entry(primary.entry_id).status, EntryStatus::Trashed);
    assert_eq!(w.entry(reference.entry_id).status, EntryStatus::Trashed);
}

#[test]
fn dx9_trashed_entries_are_hidden_but_their_asset_and_objects_remain() {
    let w = world();
    let asset = w.cat.add_asset("a.bin", 1);
    let a = add_entry(&w, asset, "a.txt");
    let b = pcs_application::catalog::create_reference(
        &w.cdeps(),
        a.entry_id,
        w.cat.root,
        Some("b.txt"),
    )
    .unwrap();
    trash_entry(&w.cdeps(), a.entry_id).unwrap();
    let listed = with_read(&w.cat.store, |r| r.list_entries(w.cat.root, None, 100)).unwrap();
    assert_eq!(
        listed.iter().map(|e| e.entry_id).collect::<Vec<_>>(),
        vec![b.entry_id]
    );
    let all = with_read(&w.cat.store, |r| r.entries_for_asset(asset)).unwrap();
    assert_eq!(
        all.len(),
        2,
        "the trashed entry still exists in the catalog"
    );
    assert_eq!(w.cat.snapshot().storage_objects.len(), 1);
    // The freed name can be used again, and a trashed entry cannot be trashed twice.
    add_entry(&w, w.cat.add_asset("c.bin", 2), "A.TXT");
    assert_eq!(
        trash_entry(&w.cdeps(), a.entry_id),
        Err(CatalogError::NotFound("entry"))
    );
}

#[test]
fn asset_scope_trashes_every_entry_and_the_asset_but_no_object_and_restore_brings_it_back() {
    let w = world();
    let asset = w.cat.add_asset("a.bin", 1);
    let e1 = add_entry(&w, asset, "one.txt");
    let e2 = pcs_application::catalog::create_reference(
        &w.cdeps(),
        e1.entry_id,
        w.cat.root,
        Some("two.txt"),
    )
    .unwrap();
    let objects_before = w.cat.snapshot().storage_objects;
    let plan = plan_delete(&w.cat.store, DeleteScope::RemoveAssetFromCatalog(asset)).unwrap();
    assert_eq!(
        (
            plan.entries_to_trash.len(),
            plan.assets_to_trash.len(),
            plan.objects_to_delete.len()
        ),
        (2, 1, 0)
    );
    assert!(
        !plan.removes_last_valid_copy,
        "physical copies remain, now unreferenced"
    );
    let report = block_on(execute_delete(
        &w.deps(),
        &plan,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    assert_eq!((report.entries_trashed, report.assets_trashed), (2, 1));
    let asset_row = w
        .cat
        .snapshot()
        .assets
        .into_iter()
        .find(|a| a.asset_id == asset)
        .unwrap();
    assert_eq!(asset_row.status, AssetStatus::Trashed);
    assert_eq!(w.cat.snapshot().storage_objects, objects_before);
    // Restoring one entry brings the asset back to ACTIVE. The other entry stays trashed.
    let r = restore_entry(&w.cdeps(), e1.entry_id, None).unwrap();
    assert!(matches!(r, RestoreEntryOutcome::Restored(_)));
    let asset_row = w
        .cat
        .snapshot()
        .assets
        .into_iter()
        .find(|a| a.asset_id == asset)
        .unwrap();
    assert_eq!(
        (asset_row.status, asset_row.deleted_at),
        (AssetStatus::Active, None)
    );
    assert_eq!(w.entry(e2.entry_id).status, EntryStatus::Trashed);
}

// ------------------------------------------------------------------ DX-8: restore of an entry

#[test]
fn dx8_restoring_an_entry_onto_a_taken_name_opens_one_conflict_and_changes_nothing() {
    let w = world();
    let asset = w.cat.add_asset("a.bin", 1);
    let old = add_entry(&w, asset, "report.txt");
    trash_entry(&w.cdeps(), old.entry_id).unwrap();
    let newer = add_entry(&w, w.cat.add_asset("b.bin", 2), "REPORT.TXT");
    let before = w.cat.snapshot();

    let out = restore_entry(&w.cdeps(), old.entry_id, None).unwrap();
    let RestoreEntryOutcome::NameCollision { conflict } = out else {
        panic!("{out:?}")
    };
    let conflicts = w.cat.snapshot();
    assert_eq!(
        w.entry(old.entry_id).status,
        EntryStatus::Trashed,
        "not restored"
    );
    assert_eq!(w.entry(newer.entry_id), newer, "the occupant is untouched");
    assert_eq!(conflicts.entries.len(), before.entries.len());
    let open = with_read(&w.cat.store, |r| r.open_conflicts()).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].conflict_id, open[0].kind),
        (conflict, ConflictKind::NameCollision)
    );
    // The same attempt again reuses the conflict.
    let again = restore_entry(&w.cdeps(), old.entry_id, None).unwrap();
    assert_eq!(again, RestoreEntryOutcome::NameCollision { conflict });
    assert_eq!(
        with_read(&w.cat.store, |r| r.open_conflicts())
            .unwrap()
            .len(),
        1
    );
    // Resolving by choosing a free name works. A taken name still conflicts.
    assert!(matches!(
        restore_entry(&w.cdeps(), old.entry_id, Some("Report.txt")).unwrap(),
        RestoreEntryOutcome::NameCollision { .. }
    ));
    let ok = restore_entry(&w.cdeps(), old.entry_id, Some("report (restored).txt")).unwrap();
    let RestoreEntryOutcome::Restored(e) = ok else {
        panic!("{ok:?}")
    };
    assert_eq!(e.name, "report (restored).txt");
    assert_eq!(w.entry(newer.entry_id), newer);
}

#[test]
fn restoring_an_entry_onto_a_folder_name_conflicts_too() {
    let w = world();
    let e = add_entry(&w, w.cat.add_asset("a.bin", 1), "docs");
    trash_entry(&w.cdeps(), e.entry_id).unwrap();
    create_folder(&w.cdeps(), w.cat.owner, w.cat.root, "Docs").unwrap();
    assert!(matches!(
        restore_entry(&w.cdeps(), e.entry_id, None).unwrap(),
        RestoreEntryOutcome::NameCollision { .. }
    ));
    assert_eq!(w.entry(e.entry_id).status, EntryStatus::Trashed);
    assert_eq!(
        restore_entry(&w.cdeps(), EntryId::from_bytes([0xEE; 16]), None),
        Err(CatalogError::NotFound("trashed entry"))
    );
}

// ------------------------------------------------------------------ DX-2, DX-3: planning and confirmation

fn add_object_row(w: &World, asset: AssetId, n: u8, verification: Verification) -> StorageObjectId {
    let oid = StorageObjectId::from_bytes(id(0xE5, n));
    let h = Sha256Digest([n; 32]);
    let mut o =
        StorageObject::new_pending(oid, asset, 1, w.cat.provider, h, 4, format!("row-{n}"), 1);
    o.mark_stored(ProviderLocator(vec![b'R', n]), 4, h, 1)
        .unwrap();
    o.record_verification(verification, 1).unwrap();
    with_write(&w.cat.store, |r| r.insert_object(&o)).unwrap();
    oid
}

#[test]
fn dx2_plans_count_valid_copies_for_every_scope() {
    let w = world();
    let a = w.cat.add_asset("a.bin", 1); // one valid copy (inserted by the helper)
    let a_second = add_object_row(&w, a, 2, Verification::VerifiedHash);
    let b = w.cat.add_asset("b.bin", 3); // a single valid copy
    let c = w.cat.add_bare_asset("c.bin", 4); // only a damaged copy
    let c_obj = add_object_row(&w, c, 5, Verification::Failed);
    let a_first = StorageObjectId::from_bytes(id(0xD1, 1));
    let b_obj = StorageObjectId::from_bytes(id(0xD1, 3));
    let plan = |s| plan_delete(&w.cat.store, s).unwrap();

    let p = plan(DeleteScope::RemoveStorageObject(a_first));
    assert_eq!(
        (p.objects_to_delete.clone(), p.removes_last_valid_copy),
        (vec![a_first], false),
        "another valid copy exists"
    );
    let p = plan(DeleteScope::RemoveStorageObject(b_obj));
    assert!(p.removes_last_valid_copy);
    assert_eq!(p.assets_losing_last_copy, vec![b]);
    let p = plan(DeleteScope::RemoveStorageObject(c_obj));
    assert!(
        !p.removes_last_valid_copy,
        "a damaged copy is not a valid copy"
    );
    let p = plan(DeleteScope::RemoveAllReplicas(a));
    assert_eq!(p.objects_to_delete.len(), 2);
    assert!(p.objects_to_delete.contains(&a_first) && p.objects_to_delete.contains(&a_second));
    assert!(p.removes_last_valid_copy && p.assets_losing_last_copy == vec![a]);
    let p = plan(DeleteScope::RemoveAllReplicas(c));
    assert!(!p.removes_last_valid_copy);

    // Planning is read-only, and refuses what cannot be done.
    let ghost = DeleteScope::RemoveStorageObject(StorageObjectId::from_bytes([0xEE; 16]));
    assert_eq!(
        plan_delete(&w.cat.store, ghost),
        Err(DeleteError::NotFound("storage object"))
    );
    assert_eq!(
        plan_delete(
            &w.cat.store,
            DeleteScope::RemoveEntry(EntryId::from_bytes([0xEE; 16]))
        ),
        Err(DeleteError::NotFound("entry"))
    );
    with_write(&w.cat.store, |r| {
        let mut o = r.get_object(a_second)?.unwrap();
        o.mark_missing(2);
        r.update_object(&o)
    })
    .unwrap();
    assert!(matches!(
        plan_delete(&w.cat.store, DeleteScope::RemoveStorageObject(a_second)),
        Err(DeleteError::IllegalState(_))
    ));
}

#[test]
fn dx3_a_weak_confirmation_is_refused_and_changes_nothing() {
    let w = world();
    let spy = Arc::new(FakeProvider::new());
    w.registry.add(w.cat.provider, spy.clone());
    let asset = w.cat.add_asset("a.bin", 1);
    let e = add_entry(&w, asset, "a.txt");
    let only = StorageObjectId::from_bytes(id(0xD1, 1));
    let plan = plan_delete(&w.cat.store, DeleteScope::RemoveAllReplicas(asset)).unwrap();
    assert!(plan.removes_last_valid_copy);
    let before = w.cat.snapshot();
    let r = block_on(execute_delete(
        &w.deps(),
        &plan,
        Confirmation::Confirmed,
        ctx(),
    ));
    assert_eq!(
        r,
        Err(DeleteError::ConfirmationRequired {
            removes_last_valid_copy: true
        })
    );
    assert_eq!(w.cat.snapshot(), before, "nothing changed");
    assert_eq!(spy.calls(), Vec::<&str>::new());
    assert_eq!(w.entry(e.entry_id).status, EntryStatus::Active);
    assert_eq!(w.state(only), ObjectState::Present);
}

#[test]
fn the_last_valid_copy_rule_is_rechecked_at_removal_even_if_the_plan_was_made_earlier() {
    let mut w = world();
    let second = add_provider(&mut w);
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o1 = w.put_object(0, asset, 1, &bytes(1000, 1));
    let o2 = w.put_object(second, asset, 2, &bytes(1000, 1));
    // While both copies exist, trashing o1 is not the last copy.
    let plan = plan_delete(&w.cat.store, DeleteScope::RemoveStorageObject(o1)).unwrap();
    assert!(!plan.removes_last_valid_copy);
    // Meanwhile the other copy goes away. The old plan is no longer enough.
    block_on(trash_storage_object(
        &w.deps(),
        o2,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    let r = block_on(execute_delete(
        &w.deps(),
        &plan,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    assert_eq!(r.objects_trashed, 0);
    assert_eq!(
        r.failed,
        vec![(
            o1,
            DeleteError::ConfirmationRequired {
                removes_last_valid_copy: true
            }
        )]
    );
    assert_eq!(w.state(o1), ObjectState::Present);
    assert_eq!(w.trash_items(0).len(), 0, "nothing was moved");
}

// ------------------------------------------------------------------ DX-4, DX-6, DX-7: physical operations

#[test]
fn dx4_trash_and_restore_a_real_object_keeps_its_bytes_and_state_transitions() {
    let mut w = world();
    let second = add_provider(&mut w);
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let data = bytes(300_000, 7);
    let o1 = w.put_object(0, asset, 1, &data);
    w.put_object(second, asset, 2, &data); // a second valid copy, so trashing o1 needs no strong confirmation
    let loc = w.cat.object(o1).locator.clone().unwrap();

    let t = block_on(trash_storage_object(
        &w.deps(),
        o1,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    let obj = w.cat.object(o1);
    assert_eq!(
        (obj.state, obj.trash_ref.clone()),
        (ObjectState::Trashed, Some(t.0.clone()))
    );
    assert!(!obj.is_valid_copy());
    let items = w.trash_items(0);
    assert_eq!(
        (items.len(), items[0].trash.clone(), items[0].state),
        (1, t.clone(), TrashItemState::Trashed)
    );
    // Not at its place any more.
    let v = block_on(
        w.roots[0]
            .provider
            .verify(loc.clone(), VerifyLevel::Size, ctx()),
    )
    .unwrap();
    assert!(!v.exists);
    // Trashing again is refused (it is not present).
    assert!(matches!(
        block_on(trash_storage_object(
            &w.deps(),
            o1,
            Confirmation::Confirmed,
            ctx()
        )),
        Err(DeleteError::IllegalState(_))
    ));

    let back = block_on(restore_storage_object(&w.deps(), o1, None, ctx())).unwrap();
    assert_eq!(back, loc, "same place");
    let obj = w.cat.object(o1);
    assert_eq!(
        (obj.state, obj.trash_ref.clone(), obj.is_valid_copy()),
        (ObjectState::Present, None, true)
    );
    assert_eq!(w.read_back(0, o1, "rb.tmp"), data, "identical bytes");
    assert_eq!(w.trash_items(0).len(), 0);

    // Restore to another place: the catalog follows the provider's answer.
    block_on(trash_storage_object(
        &w.deps(),
        o1,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    let alt = pcs_infra_localdisk::locator::Locator::Managed([0x77; 16]).encode();
    let placed = block_on(restore_storage_object(
        &w.deps(),
        o1,
        Some(alt.clone()),
        ctx(),
    ))
    .unwrap();
    assert_eq!(placed, alt);
    assert_eq!(w.cat.object(o1).locator, Some(alt));
    assert_eq!(w.read_back(0, o1, "rb2.tmp"), data);
}

#[test]
fn trashing_the_last_valid_copy_needs_the_strongest_confirmation_and_moves_nothing_without_it() {
    let w = world();
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o = w.put_object(0, asset, 1, &bytes(5000, 1));
    let r = block_on(trash_storage_object(
        &w.deps(),
        o,
        Confirmation::Confirmed,
        ctx(),
    ));
    assert_eq!(
        r,
        Err(DeleteError::ConfirmationRequired {
            removes_last_valid_copy: true
        })
    );
    assert_eq!(w.state(o), ObjectState::Present);
    assert_eq!(w.trash_items(0).len(), 0);
    block_on(trash_storage_object(
        &w.deps(),
        o,
        Confirmation::ConfirmedIncludingLastCopy,
        ctx(),
    ))
    .unwrap();
    assert_eq!(w.state(o), ObjectState::Trashed);
}

#[test]
fn dx6_purge_is_separate_confirmed_and_checks_the_last_copy() {
    let mut w = world();
    let second = add_provider(&mut w);
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o1 = w.put_object(0, asset, 1, &bytes(4000, 1));
    let o2 = w.put_object(second, asset, 2, &bytes(4000, 1));
    block_on(trash_storage_object(
        &w.deps(),
        o1,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    // o2 is still a valid copy: a plain confirmation purges o1.
    assert_eq!(
        block_on(purge_storage_object(
            &w.deps(),
            o1,
            Confirmation::Confirmed,
            ctx()
        )),
        Ok(PurgeOutcome::Purged)
    );
    assert_eq!(w.state(o1), ObjectState::Deleted);
    assert_eq!(w.trash_items(0).len(), 0, "gone from the provider");
    // A copy that is not trashed cannot be purged.
    assert!(matches!(
        block_on(purge_storage_object(
            &w.deps(),
            o2,
            Confirmation::Confirmed,
            ctx()
        )),
        Err(DeleteError::IllegalState(_))
    ));
    // o2 is now the last copy: trash and purge both need the strongest confirmation.
    block_on(trash_storage_object(
        &w.deps(),
        o2,
        Confirmation::ConfirmedIncludingLastCopy,
        ctx(),
    ))
    .unwrap();
    let r = block_on(purge_storage_object(
        &w.deps(),
        o2,
        Confirmation::Confirmed,
        ctx(),
    ));
    assert_eq!(
        r,
        Err(DeleteError::ConfirmationRequired {
            removes_last_valid_copy: true
        })
    );
    assert_eq!(w.state(o2), ObjectState::Trashed);
    assert_eq!(
        w.trash_items(second).len(),
        1,
        "still in the provider's trash"
    );
    assert_eq!(
        block_on(purge_storage_object(
            &w.deps(),
            o2,
            Confirmation::ConfirmedIncludingLastCopy,
            ctx()
        )),
        Ok(PurgeOutcome::Purged)
    );
    assert_eq!(w.state(o2), ObjectState::Deleted);
}

#[test]
fn a_damaged_trash_item_stays_trashed_until_the_strongest_confirmation() {
    let mut w = world();
    let second = add_provider(&mut w);
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o1 = w.put_object(0, asset, 1, &bytes(2000, 3));
    w.put_object(second, asset, 2, &bytes(2000, 3)); // another valid copy: no last-copy issue
    let t = block_on(trash_storage_object(
        &w.deps(),
        o1,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    let item = w.roots[0]
        .root
        .join(".pcs-trash")
        .join(std::str::from_utf8(&t.0).unwrap());
    std::fs::remove_file(item.join("meta.pcs")).unwrap(); // the provider can no longer vouch for it
    let r = block_on(purge_storage_object(
        &w.deps(),
        o1,
        Confirmation::Confirmed,
        ctx(),
    ));
    assert!(
        matches!(r, Err(DeleteError::Provider(ProviderError::Permanent(_)))),
        "{r:?}"
    );
    assert_eq!(
        w.state(o1),
        ObjectState::Trashed,
        "back in the trash after the refusal"
    );
    assert!(item.join("payload").exists(), "nothing was removed");
    assert_eq!(
        block_on(purge_storage_object(
            &w.deps(),
            o1,
            Confirmation::ConfirmedIncludingLastCopy,
            ctx()
        )),
        Ok(PurgeOutcome::Purged)
    );
    assert_eq!(w.state(o1), ObjectState::Deleted);
}

#[test]
fn dx7_removing_all_replicas_trashes_every_copy_and_keeps_entries_and_asset() {
    let mut w = world();
    let second = add_provider(&mut w);
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let e = add_entry(&w, asset, "a.txt");
    let o1 = w.put_object(0, asset, 1, &bytes(3000, 1));
    let o2 = w.put_object(second, asset, 2, &bytes(3000, 1));
    let plan = plan_delete(&w.cat.store, DeleteScope::RemoveAllReplicas(asset)).unwrap();
    assert!(plan.removes_last_valid_copy);
    assert_eq!(
        block_on(execute_delete(
            &w.deps(),
            &plan,
            Confirmation::Confirmed,
            ctx()
        )),
        Err(DeleteError::ConfirmationRequired {
            removes_last_valid_copy: true
        })
    );
    assert_eq!(
        (w.state(o1), w.state(o2)),
        (ObjectState::Present, ObjectState::Present)
    );
    let r = block_on(execute_delete(
        &w.deps(),
        &plan,
        Confirmation::ConfirmedIncludingLastCopy,
        ctx(),
    ))
    .unwrap();
    assert_eq!(
        (r.objects_trashed, r.failed.len(), r.entries_trashed),
        (2, 0, 0)
    );
    assert_eq!(
        (w.state(o1), w.state(o2)),
        (ObjectState::Trashed, ObjectState::Trashed)
    );
    assert_eq!(
        (w.trash_items(0).len(), w.trash_items(second).len()),
        (1, 1)
    );
    assert_eq!(
        w.entry(e.entry_id).status,
        EntryStatus::Active,
        "the entry remains"
    );
    let a = w
        .cat
        .snapshot()
        .assets
        .into_iter()
        .find(|a| a.asset_id == asset)
        .unwrap();
    assert_eq!(a.status, AssetStatus::Active);
}

// ------------------------------------------------------------------ DX-5: crashes and recovery

#[test]
fn dx5_a_crash_at_every_physical_step_is_repaired_from_the_providers_state() {
    // (failpoint, operation, expected state after recovery, which counter moves)
    for point in [
        "del.trash.after_intent",
        "del.trash.after_provider",
        "del.purge.after_intent",
        "del.purge.after_provider",
        "del.restore.after_provider",
    ] {
        let w = world();
        let asset = w.cat.add_bare_asset("a.bin", 1);
        let data = bytes(10_000, 5);
        let o = w.put_object(0, asset, 1, &data);
        let pid = w.roots[0].id;
        let conf = Confirmation::ConfirmedIncludingLastCopy;
        let crash = |name| crash_ctx(name);
        // Bring the object to the state the failing step starts from.
        if point.starts_with("del.purge") || point.starts_with("del.restore") {
            block_on(trash_storage_object(&w.deps(), o, conf, ctx())).unwrap();
        }
        let r = match point {
            "del.trash.after_intent" | "del.trash.after_provider" => {
                block_on(trash_storage_object(&w.deps(), o, conf, crash(point))).map(drop)
            }
            "del.purge.after_intent" | "del.purge.after_provider" => {
                block_on(purge_storage_object(&w.deps(), o, conf, crash(point))).map(drop)
            }
            _ => block_on(restore_storage_object(&w.deps(), o, None, crash(point))).map(drop),
        };
        assert_eq!(r, Err(DeleteError::Crash(point)), "{point}");

        let (expect_state, check): (ObjectState, fn(&PhysicalRecovery) -> bool) = match point {
            "del.trash.after_intent" => (ObjectState::Present, |r| r.rolled_back == 1),
            "del.trash.after_provider" => (ObjectState::Trashed, |r| r.trash_completed == 1),
            "del.purge.after_intent" => (ObjectState::Trashed, |r| r.rolled_back == 1),
            "del.purge.after_provider" => (ObjectState::Deleted, |r| r.purge_completed == 1),
            _ => (ObjectState::Present, |r| r.restore_completed == 1),
        };
        let mid = w.state(o);
        assert!(
            matches!(mid, ObjectState::Deleting) || point == "del.restore.after_provider",
            "{point}: the intent was written before the provider call (state {mid:?})"
        );
        let rep = block_on(recover_physical_removals(&w.deps(), pid, ctx())).unwrap();
        assert!(check(&rep), "{point}: {rep:?}");
        assert_eq!(w.state(o), expect_state, "{point}");
        // Recovery is idempotent.
        assert_eq!(
            block_on(recover_physical_removals(&w.deps(), pid, ctx())).unwrap(),
            PhysicalRecovery::default(),
            "{point}"
        );
        // The data is where the state says it is.
        match expect_state {
            ObjectState::Present => assert_eq!(w.read_back(0, o, "rb.tmp"), data, "{point}"),
            ObjectState::Trashed => {
                assert_eq!(w.trash_items(0).len(), 1, "{point}");
                assert_eq!(
                    w.trash_items(0)[0].trash.0,
                    w.cat.object(o).trash_ref.unwrap(),
                    "{point}: the catalog names the provider's item"
                );
            }
            _ => assert_eq!(w.trash_items(0).len(), 0, "{point}"),
        }
        assert!(
            with_read(&w.cat.store, |r| r.open_conflicts())
                .unwrap()
                .is_empty(),
            "{point}: a clean repair opens no conflict"
        );
    }
}

#[test]
fn a_crash_inside_the_provider_is_repaired_after_the_provider_reopens() {
    let mut w = world();
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let data = bytes(50_000, 9);
    let o = w.put_object(0, asset, 1, &data);
    // The provider dies after moving the payload, before finishing its own journal.
    let r = block_on(trash_storage_object(
        &w.deps(),
        o,
        Confirmation::ConfirmedIncludingLastCopy,
        crash_ctx("ld.trash.after_move"),
    ));
    assert_eq!(r, Err(DeleteError::Crash("ld.trash.after_move")));
    assert_eq!(w.state(o), ObjectState::Deleting);
    // A new provider instance recovers its own journal when it opens; then the application repairs.
    let (root, hook, pid) = (
        w.roots[0].root.clone(),
        w.roots[0].hook.clone(),
        w.roots[0].id,
    );
    let reopened = open_root(&root, &hook);
    w.registry.add(pid, reopened.clone());
    w.roots[0].provider = reopened;
    let rep = block_on(recover_physical_removals(&w.deps(), pid, ctx())).unwrap();
    assert_eq!(rep.trash_completed, 1, "{rep:?}");
    assert_eq!(w.state(o), ObjectState::Trashed);
    block_on(restore_storage_object(&w.deps(), o, None, ctx())).unwrap();
    assert_eq!(w.read_back(0, o, "rb.tmp"), data);
}

#[test]
fn recovery_marks_an_object_missing_when_the_provider_has_it_nowhere() {
    let w = world();
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o = w.put_object(0, asset, 1, &bytes(100, 1));
    let r = block_on(trash_storage_object(
        &w.deps(),
        o,
        Confirmation::ConfirmedIncludingLastCopy,
        crash_ctx("del.trash.after_intent"),
    ));
    assert_eq!(r, Err(DeleteError::Crash("del.trash.after_intent")));
    // Someone removed the file behind PCS's back.
    let path = w.roots[0].root.join("objects");
    for shard in std::fs::read_dir(path).unwrap() {
        for f in std::fs::read_dir(shard.unwrap().path()).unwrap() {
            std::fs::remove_file(f.unwrap().path()).unwrap();
        }
    }
    let rep = block_on(recover_physical_removals(&w.deps(), w.roots[0].id, ctx())).unwrap();
    assert_eq!(rep.missing, 1, "{rep:?}");
    assert_eq!(w.state(o), ObjectState::Missing);
    let c = with_read(&w.cat.store, |r| r.open_conflicts()).unwrap();
    assert_eq!((c.len(), c[0].kind), (1, ConflictKind::RemoteMissing));
}

// ------------------------------------------------------------------ DX-10 and concurrency

#[test]
fn dx10_a_provider_restore_that_collides_leaves_the_object_trashed_with_a_valid_reference() {
    let mut w = world();
    let second = add_provider(&mut w);
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let data = bytes(80_000, 2);
    let o = w.put_object(0, asset, 1, &data);
    w.put_object(second, asset, 2, &data);
    let t = block_on(trash_storage_object(
        &w.deps(),
        o,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    let target = {
        let loc = w.cat.object(o).locator.unwrap();
        match pcs_infra_localdisk::locator::Locator::decode(&loc).unwrap() {
            pcs_infra_localdisk::locator::Locator::Managed(id) => {
                let h: String = id.iter().map(|b| format!("{b:02x}")).collect();
                w.roots[0]
                    .root
                    .join("objects")
                    .join(&h[..2])
                    .join(format!("{h}.obj"))
            }
            other => panic!("{other:?}"),
        }
    };
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    // Another process creates the place between the provider's check and its commit (M2.6a).
    w.roots[0]
        .hook
        .arm("ld.move.rename", target.clone(), b"FOREIGN");

    let r = block_on(restore_storage_object(&w.deps(), o, None, ctx()));
    assert!(
        matches!(r, Err(DeleteError::Provider(ProviderError::Collision(_)))),
        "{r:?}"
    );
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"FOREIGN",
        "the other file is untouched"
    );
    let obj = w.cat.object(o);
    assert_eq!(
        (obj.state, obj.trash_ref),
        (ObjectState::Trashed, Some(t.0.clone())),
        "catalog unchanged, reference valid"
    );
    let items = w.trash_items(0);
    assert_eq!(
        (items.len(), items[0].trash.clone(), items[0].state),
        (1, t, TrashItemState::Trashed)
    );
    // Once the other file is gone, the same reference restores the object.
    std::fs::remove_file(&target).unwrap();
    block_on(restore_storage_object(&w.deps(), o, None, ctx())).unwrap();
    assert_eq!(w.state(o), ObjectState::Present);
    assert_eq!(w.read_back(0, o, "rb.tmp"), data);
}

#[test]
fn operations_on_one_object_never_interleave() {
    let w = world();
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o = w.put_object(0, asset, 1, &bytes(2000, 1));
    // A held lock makes every operation on the object report Busy and change nothing.
    let held = w.locks.try_lock(o.as_bytes()).unwrap();
    let before = w.cat.snapshot();
    let conf = Confirmation::ConfirmedIncludingLastCopy;
    assert_eq!(
        block_on(trash_storage_object(&w.deps(), o, conf, ctx())),
        Err(DeleteError::Busy)
    );
    assert_eq!(
        block_on(restore_storage_object(&w.deps(), o, None, ctx())),
        Err(DeleteError::Busy)
    );
    assert_eq!(
        block_on(purge_storage_object(&w.deps(), o, conf, ctx())),
        Err(DeleteError::Busy)
    );
    assert_eq!(w.cat.snapshot(), before);
    drop(held);
    // Two racing trashes of the same object: exactly one succeeds (the other is Busy or sees it trashed).
    let deps = w.deps();
    let futs: Vec<_> = (0..2)
        .map(|_| trash_storage_object(&deps, o, conf, ctx()))
        .collect();
    let results = run_bounded(2, futs);
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    assert!(
        results
            .iter()
            .filter_map(|r| r.as_ref().err())
            .all(|e| matches!(e, DeleteError::Busy | DeleteError::IllegalState(_))),
        "{results:?}"
    );
    assert_eq!(w.state(o), ObjectState::Trashed);
    assert_eq!(w.trash_items(0).len(), 1, "one trash item, not two");
    assert!(!w.locks.is_locked(o.as_bytes()), "the lock is released");
}

#[test]
fn an_unknown_provider_changes_nothing() {
    let w = world();
    let asset = w.cat.add_bare_asset("a.bin", 1);
    let o = w.put_object(0, asset, 1, &bytes(100, 1));
    let empty = MapRegistry::new();
    let deps = DeleteDeps {
        providers: &empty,
        ..w.deps()
    };
    let before = w.cat.snapshot();
    let r = block_on(trash_storage_object(
        &deps,
        o,
        Confirmation::ConfirmedIncludingLastCopy,
        ctx(),
    ));
    assert_eq!(r, Err(DeleteError::UnknownProvider));
    assert_eq!(w.cat.snapshot(), before, "no intent was written");
}
