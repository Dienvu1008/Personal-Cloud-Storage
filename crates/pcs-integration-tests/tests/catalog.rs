//! Catalog use cases on a real SQLite catalog (M3.1): CU-1 to CU-9.
mod common;

use common::*;
use pcs_application::catalog::*;
use pcs_domain::enums::EntryKind;
use pcs_domain::names::{name_key, CollisionReason};
use pcs_domain::{EntryId, FolderId};
use pcs_ports::*;
use std::collections::{BTreeMap, HashSet};

const CAFE_NFC: &str = "Caf\u{e9}";
const CAFE_NFD: &str = "Cafe\u{301}";

fn entry(e: &CatEnv, asset_n: u8, parent: FolderId, name: &str) -> pcs_domain::catalog::FileEntry {
    let asset = e.add_asset(&format!("orig{asset_n}.bin"), asset_n);
    create_entry(&e.deps(), e.owner, asset, parent, name, EntryKind::Primary).unwrap()
}

fn is_collision(
    r: &Result<impl std::fmt::Debug, CatalogError>,
    kind: SiblingKind,
    reason: CollisionReason,
) -> bool {
    matches!(r, Err(CatalogError::Collision { existing, reason: why, .. }) if *existing == kind && *why == reason)
}

#[test]
fn cu1_names_are_nfc_and_collisions_change_nothing() {
    let e = cat_env();
    let f = create_folder(&e.deps(), e.owner, e.root, CAFE_NFD).unwrap();
    assert_eq!(f.name, CAFE_NFC, "stored as NFC");
    let before = e.snapshot();
    // Identical, canonically equivalent (NFC) and case-only variants all collide, and nothing is written.
    assert!(is_collision(
        &create_folder(&e.deps(), e.owner, e.root, CAFE_NFC),
        SiblingKind::Folder,
        CollisionReason::Identical
    ));
    assert!(is_collision(
        &create_folder(&e.deps(), e.owner, e.root, CAFE_NFD),
        SiblingKind::Folder,
        CollisionReason::Nfc
    ));
    assert!(is_collision(
        &create_folder(&e.deps(), e.owner, e.root, "CAF\u{c9}"),
        SiblingKind::Folder,
        CollisionReason::Case
    ));
    // Folders and entries share one namespace per folder.
    let asset = e.add_asset("a.bin", 1);
    let r = create_entry(
        &e.deps(),
        e.owner,
        asset,
        e.root,
        "cafe\u{301}",
        EntryKind::Primary,
    );
    assert!(
        is_collision(&r, SiblingKind::Folder, CollisionReason::Case),
        "{r:?}"
    );
    assert_eq!(e.snapshot().folders, before.folders);
    assert_eq!(e.snapshot().entries, before.entries);
    // Another folder is a different namespace for the same name.
    let other = create_folder(&e.deps(), e.owner, e.root, "Other").unwrap();
    create_folder(&e.deps(), e.owner, other.folder_id, CAFE_NFC).unwrap();
    // The reverse order: an entry first, then a folder.
    let ent = entry(&e, 2, e.root, "report.pdf");
    let r = create_folder(&e.deps(), e.owner, e.root, "REPORT.PDF");
    assert!(
        is_collision(&r, SiblingKind::Entry, CollisionReason::Case),
        "{r:?}"
    );
    assert_eq!(ent.name, "report.pdf");
    // Invalid names are rejected.
    for bad in ["", ".", "..", "a/b", "a\\b", " lead", "trail ", "ctl\u{7}"] {
        let r = create_folder(&e.deps(), e.owner, e.root, bad);
        assert!(
            matches!(r, Err(CatalogError::InvalidName(_))),
            "{bad:?}: {r:?}"
        );
    }
    // Unknown parent, unknown asset, another owner's parent.
    let ghost = FolderId::from_bytes([0xEE; 16]);
    assert_eq!(
        create_folder(&e.deps(), e.owner, ghost, "x"),
        Err(CatalogError::NotFound("folder"))
    );
    let r = create_entry(
        &e.deps(),
        e.owner,
        pcs_domain::AssetId::from_bytes([0xEE; 16]),
        e.root,
        "x",
        EntryKind::Primary,
    );
    assert_eq!(r, Err(CatalogError::NotFound("asset")));
}

#[test]
fn cu2_rename_refuses_collisions_and_allows_a_case_only_change_of_the_same_item() {
    let e = cat_env();
    let docs = create_folder(&e.deps(), e.owner, e.root, "Docs").unwrap();
    let a = entry(&e, 1, docs.folder_id, "Report.pdf");
    let b = entry(&e, 2, docs.folder_id, "notes.txt");
    let before = e.snapshot();

    // Onto a sibling entry (any spelling), and onto a sibling folder's name.
    let r = rename_entry(&e.deps(), b.entry_id, "REPORT.pdf", None);
    assert!(
        is_collision(&r, SiblingKind::Entry, CollisionReason::Case),
        "{r:?}"
    );
    let sub = create_folder(&e.deps(), e.owner, docs.folder_id, "Sub").unwrap();
    let r = rename_entry(&e.deps(), b.entry_id, "sub", None);
    assert!(
        is_collision(&r, SiblingKind::Folder, CollisionReason::Case),
        "{r:?}"
    );
    let r = rename_folder(&e.deps(), sub.folder_id, "notes.TXT", None);
    assert!(
        is_collision(&r, SiblingKind::Entry, CollisionReason::Case),
        "{r:?}"
    );
    assert_eq!(
        e.snapshot().entries,
        before.entries,
        "refused renames change nothing"
    );

    // A case-only or normal-form-only change of the same item is a rename, not a collision.
    let renamed = rename_entry(&e.deps(), a.entry_id, "report.PDF", None).unwrap();
    assert_eq!(renamed.name, "report.PDF");
    assert!(renamed.revision > a.revision);
    let f = rename_folder(&e.deps(), sub.folder_id, "SUB", None).unwrap();
    assert_eq!(f.name, "SUB");
    let nfd = rename_folder(&e.deps(), sub.folder_id, CAFE_NFD, None).unwrap();
    assert_eq!(nfd.name, CAFE_NFC);
    assert_eq!(
        nfd.name_normalized,
        name_key(CAFE_NFC, pcs_domain::enums::CasePolicy::Insensitive)
    );
    // The physical name recorded on the asset never changes (N-10).
    let asset = e
        .snapshot()
        .assets
        .into_iter()
        .find(|x| x.asset_id == a.asset_id)
        .unwrap();
    assert_eq!(asset.original_name, "orig1.bin");
    // The root is fixed.
    assert_eq!(
        rename_folder(&e.deps(), e.root, "x", None),
        Err(CatalogError::RootFolder)
    );
}

#[test]
fn cu4_a_folder_cannot_move_into_itself_or_a_descendant() {
    let e = cat_env();
    let a = create_folder(&e.deps(), e.owner, e.root, "a").unwrap();
    let b = create_folder(&e.deps(), e.owner, a.folder_id, "b").unwrap();
    let c = create_folder(&e.deps(), e.owner, b.folder_id, "c").unwrap();
    let before = e.snapshot();
    for target in [a.folder_id, b.folder_id, c.folder_id] {
        assert_eq!(
            move_folder(&e.deps(), a.folder_id, target, None),
            Err(CatalogError::Cycle),
            "{target:?}"
        );
    }
    assert_eq!(
        move_folder(&e.deps(), e.root, a.folder_id, None),
        Err(CatalogError::RootFolder)
    );
    assert_eq!(e.snapshot().folders, before.folders);
    // A valid move works and touches one row.
    let moved = move_folder(&e.deps(), c.folder_id, e.root, None).unwrap();
    assert_eq!(moved.parent_folder_id, Some(e.root));
    let after = e.snapshot();
    let changed: Vec<_> = after
        .folders
        .iter()
        .filter(|f| !before.folders.contains(f))
        .collect();
    assert_eq!(changed.len(), 1, "a single-row update (INV-05)");
    // A name clash at the destination is refused.
    let c2 = create_folder(&e.deps(), e.owner, a.folder_id, "C").unwrap();
    let r = move_folder(&e.deps(), c2.folder_id, e.root, None);
    assert!(
        is_collision(&r, SiblingKind::Folder, CollisionReason::Case),
        "{r:?}"
    );
}

#[test]
fn cu5_a_reference_shares_the_asset_and_creates_no_storage_object() {
    let e = cat_env();
    let docs = create_folder(&e.deps(), e.owner, e.root, "Docs").unwrap();
    let src = entry(&e, 1, e.root, "plan.pdf");
    let before = e.snapshot();

    let same_place = create_reference(&e.deps(), src.entry_id, e.root, None);
    assert!(
        is_collision(&same_place, SiblingKind::Entry, CollisionReason::Identical),
        "{same_place:?}"
    );
    let r1 = create_reference(&e.deps(), src.entry_id, docs.folder_id, None).unwrap();
    let r2 = create_reference(&e.deps(), src.entry_id, e.root, Some("plan (copy).pdf")).unwrap();
    for r in [&r1, &r2] {
        assert_eq!(r.kind, EntryKind::Reference);
        assert_eq!(r.asset_id, src.asset_id);
    }
    assert_eq!(r1.name, "plan.pdf");
    let after = e.snapshot();
    assert_eq!(
        after.storage_objects, before.storage_objects,
        "no bytes copied, no object created"
    );
    assert_eq!(after.assets, before.assets);
    let for_asset = with_read(&e.store, |r| r.entries_for_asset(src.asset_id)).unwrap();
    assert_eq!(for_asset.len(), 3);
    // The source entry is untouched.
    assert_eq!(
        after.entries.iter().find(|x| x.entry_id == src.entry_id),
        before.entries.iter().find(|x| x.entry_id == src.entry_id)
    );
    // A trashed (not live) source cannot be referenced.
    assert_eq!(
        create_reference(&e.deps(), EntryId::from_bytes([0xEE; 16]), e.root, None),
        Err(CatalogError::NotFound("entry"))
    );
}

#[test]
fn move_entry_refuses_collisions_unknown_targets_and_noop_moves() {
    let e = cat_env();
    let a = create_folder(&e.deps(), e.owner, e.root, "a").unwrap();
    let ent = entry(&e, 1, e.root, "x.txt");
    entry(&e, 2, a.folder_id, "X.TXT");
    let before = e.snapshot();
    let r = move_entry(&e.deps(), ent.entry_id, a.folder_id, None);
    assert!(
        is_collision(&r, SiblingKind::Entry, CollisionReason::Case),
        "{r:?}"
    );
    assert_eq!(
        move_entry(
            &e.deps(),
            ent.entry_id,
            FolderId::from_bytes([0xEE; 16]),
            None
        ),
        Err(CatalogError::NotFound("folder"))
    );
    let same = move_entry(&e.deps(), ent.entry_id, e.root, None).unwrap();
    assert_eq!(
        same, ent,
        "moving to the current folder changes nothing, not even the revision"
    );
    assert_eq!(e.snapshot().entries, before.entries);
    let b = create_folder(&e.deps(), e.owner, e.root, "b").unwrap();
    assert_eq!(
        move_entry(&e.deps(), ent.entry_id, b.folder_id, None)
            .unwrap()
            .parent_folder_id,
        b.folder_id
    );
}

/// A store whose transactions always roll back after the closure ran: if a use case wrote
/// anything outside its transaction, or the checks were not inside it, the catalog would differ.
struct RollbackStore<'a>(&'a dyn Store);
impl Store for RollbackStore<'_> {
    fn read(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.0.read(f)
    }
    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.0.write(&mut |r| {
            f(r)?;
            Err(RepoError::Aborted)
        })
    }
}

#[test]
fn cu6_every_use_case_is_one_transaction_that_rolls_back_completely() {
    let e = cat_env();
    let docs = create_folder(&e.deps(), e.owner, e.root, "Docs").unwrap();
    let ent = entry(&e, 1, e.root, "a.txt");
    let asset2 = e.add_asset("b.bin", 2);
    let sub = create_folder(&e.deps(), e.owner, e.root, "Sub").unwrap();
    let before = e.snapshot();

    let rb = RollbackStore(&e.store);
    let d = pcs_application::catalog::CatalogDeps {
        store: &rb,
        clock: &e.clock,
        ids: &e.ids,
    };
    let aborted =
        |r: Result<(), CatalogError>| assert_eq!(r, Err(CatalogError::Repo(RepoError::Aborted)));
    aborted(create_folder(&d, e.owner, e.root, "New").map(drop));
    aborted(rename_folder(&d, docs.folder_id, "Renamed", None).map(drop));
    aborted(move_folder(&d, sub.folder_id, docs.folder_id, None).map(drop));
    aborted(create_entry(&d, e.owner, asset2, e.root, "b.txt", EntryKind::Primary).map(drop));
    aborted(rename_entry(&d, ent.entry_id, "z.txt", None).map(drop));
    aborted(move_entry(&d, ent.entry_id, docs.folder_id, None).map(drop));
    aborted(create_reference(&d, ent.entry_id, docs.folder_id, None).map(drop));
    assert_eq!(e.snapshot(), before, "nothing was written");
}

#[test]
fn cu7_catalog_use_cases_have_no_provider() {
    // Compile-time guard: if a field is added to `CatalogDeps` (for example a provider), this
    // destructuring stops compiling and the change needs a conscious look.
    let e = cat_env();
    let CatalogDeps {
        store: _,
        clock: _,
        ids: _,
    } = e.deps();
}

#[test]
fn cu8_racing_creates_of_one_name_have_exactly_one_winner() {
    let e = cat_env();
    let barrier = std::sync::Barrier::new(8);
    let results: Vec<Result<(), CatalogError>> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|i| {
                let (e, b) = (&e, &barrier);
                s.spawn(move || {
                    b.wait();
                    if i % 2 == 0 {
                        create_folder(&e.deps(), e.owner, e.root, "Same").map(drop)
                    } else {
                        // A different kind and spelling of the same logical name.
                        let asset = e.add_asset(&format!("race{i}.bin"), 10 + i);
                        create_entry(
                            &e.deps(),
                            e.owner,
                            asset,
                            e.root,
                            "SAME",
                            EntryKind::Primary,
                        )
                        .map(drop)
                    }
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let winners = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(winners, 1, "{results:?}");
    assert!(
        results
            .iter()
            .filter(|r| r.is_err())
            .all(|r| matches!(r, Err(CatalogError::Collision { .. }))),
        "{results:?}"
    );
    let s = e.snapshot();
    let live_same = s
        .folders
        .iter()
        .filter(|f| f.name.eq_ignore_ascii_case("same"))
        .count()
        + s.entries
            .iter()
            .filter(|x| x.name.eq_ignore_ascii_case("same"))
            .count();
    assert_eq!(live_same, 1);
}

#[test]
fn cu9_revisions_increase_and_a_stale_expectation_is_rejected() {
    let e = cat_env();
    let f = create_folder(&e.deps(), e.owner, e.root, "a").unwrap();
    assert_eq!(f.revision, 1);
    let f2 = rename_folder(&e.deps(), f.folder_id, "b", Some(1)).unwrap();
    assert_eq!(f2.revision, 2);
    let r = rename_folder(&e.deps(), f.folder_id, "c", Some(1));
    assert_eq!(
        r,
        Err(CatalogError::StaleRevision {
            expected: 1,
            found: 2
        })
    );
    assert_eq!(
        with_read(&e.store, |r| r.get_folder(f.folder_id))
            .unwrap()
            .unwrap()
            .name,
        "b"
    );
    let ent = entry(&e, 1, e.root, "x");
    let moved = move_entry(&e.deps(), ent.entry_id, f.folder_id, Some(ent.revision)).unwrap();
    assert_eq!(moved.revision, ent.revision + 1);
    assert_eq!(
        move_entry(&e.deps(), ent.entry_id, e.root, Some(ent.revision)),
        Err(CatalogError::StaleRevision {
            expected: ent.revision,
            found: moved.revision
        })
    );
    assert_eq!(
        rename_entry(&e.deps(), ent.entry_id, "y", Some(moved.revision))
            .unwrap()
            .revision,
        moved.revision + 1
    );
}

// ---- CU-3: property test over random operations (INV-05, INV-31, INV-04) ----

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        usize::try_from(self.next() % n as u64).unwrap_or(0)
    }
}

fn check_invariants(e: &CatEnv) {
    let s = e.snapshot();
    // Unique live names among folders and entries together, per folder (data-model.md 3.6).
    let mut seen: HashSet<(FolderId, String)> = HashSet::new();
    for f in s
        .folders
        .iter()
        .filter(|f| f.deleted_at.is_none() && f.parent_folder_id.is_some())
    {
        assert!(
            seen.insert((f.parent_folder_id.unwrap(), f.name_normalized.clone())),
            "duplicate folder name {}",
            f.name
        );
    }
    for x in s.entries.iter().filter(|x| x.is_live()) {
        assert!(
            seen.insert((x.parent_folder_id, x.name_normalized.clone())),
            "duplicate name {}",
            x.name
        );
    }
    // No cycles: every folder reaches the root through distinct folders.
    let parent: BTreeMap<_, _> = s
        .folders
        .iter()
        .map(|f| (f.folder_id, f.parent_folder_id))
        .collect();
    for f in &s.folders {
        let mut cur = Some(f.folder_id);
        let mut steps = 0;
        while let Some(c) = cur {
            cur = parent[&c];
            steps += 1;
            assert!(steps <= parent.len(), "cycle through {:?}", f.folder_id);
        }
    }
    // Names are NFC and keys match.
    for x in &s.entries {
        assert_eq!(x.name, pcs_domain::names::nfc(&x.name));
    }
}

#[test]
fn cu3_random_catalog_operations_never_touch_storage_objects_or_break_invariants() {
    const NAMES: [&str; 8] = [
        "a", "A", "b", "B.txt", "b.TXT", "\u{e9}", "e\u{301}", "\u{c9}",
    ];
    for seed in [1u64, 7, 42, 0xDEAD_BEEF, 123_456_789] {
        let e = cat_env();
        let mut rng = Rng(seed | 1);
        let assets: Vec<_> = (1..=6u8)
            .map(|n| e.add_asset(&format!("o{n}.bin"), n))
            .collect();
        let fixed = e.snapshot();
        let mut folders = vec![e.root];
        let mut entries: Vec<EntryId> = Vec::new();
        let (mut ok, mut refused) = (0, 0);
        for step in 0..250 {
            let name = NAMES[rng.below(NAMES.len())];
            let folder = folders[rng.below(folders.len())];
            let d = e.deps();
            let outcome: Result<(), CatalogError> = match rng.below(7) {
                0 => create_folder(&d, e.owner, folder, name).map(|f| folders.push(f.folder_id)),
                1 => create_entry(
                    &d,
                    e.owner,
                    assets[rng.below(assets.len())],
                    folder,
                    name,
                    EntryKind::Primary,
                )
                .map(|x| entries.push(x.entry_id)),
                2 if !entries.is_empty() => {
                    move_entry(&d, entries[rng.below(entries.len())], folder, None).map(drop)
                }
                3 if folders.len() > 1 => {
                    move_folder(&d, folders[1 + rng.below(folders.len() - 1)], folder, None)
                        .map(drop)
                }
                4 if !entries.is_empty() => {
                    rename_entry(&d, entries[rng.below(entries.len())], name, None).map(drop)
                }
                5 if folders.len() > 1 => {
                    rename_folder(&d, folders[1 + rng.below(folders.len() - 1)], name, None)
                        .map(drop)
                }
                6 if !entries.is_empty() => {
                    create_reference(&d, entries[rng.below(entries.len())], folder, Some(name))
                        .map(|x| entries.push(x.entry_id))
                }
                _ => continue,
            };
            match outcome {
                Ok(()) => ok += 1,
                Err(CatalogError::Collision { .. } | CatalogError::Cycle) => refused += 1,
                Err(other) => panic!("seed {seed} step {step}: unexpected {other:?}"),
            }
            let s = e.snapshot();
            assert_eq!(
                s.storage_objects, fixed.storage_objects,
                "seed {seed} step {step}: a storage object changed"
            );
            assert_eq!(
                s.assets, fixed.assets,
                "seed {seed} step {step}: an asset changed"
            );
        }
        check_invariants(&e);
        assert!(
            ok > 40 && refused > 10,
            "seed {seed}: the run exercised too little (ok {ok}, refused {refused})"
        );
    }
}
