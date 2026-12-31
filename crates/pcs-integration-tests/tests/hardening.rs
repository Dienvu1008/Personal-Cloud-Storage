//! H-6 (M3.7): review items of M3 that were probed with new tests: the last-valid-copy rule under a
//! race, and a corrupted catalog file. Each test states what it would have caught.
mod common;

use common::eng::*;
use pcs_application::delete::{DeleteDeps, DeleteError};
use pcs_application::physical::trash_storage_object;
use pcs_domain::delete::Confirmation;
use pcs_domain::enums::*;
use pcs_domain::StorageObjectId;
use pcs_infra_sqlite::SqliteStore;
use pcs_testkit::*;
use std::sync::Barrier;

fn deps(w: &W) -> DeleteDeps<'_> {
    DeleteDeps {
        store: &w.cat.store,
        clock: &w.clock,
        ids: &w.cat.ids,
        providers: &w.registry,
        locks: &w.engine.locks,
    }
}

/// Two replicas of one asset are trashed at the same moment, each by its own caller with only a
/// plain confirmation. Each caller sees the other copy as valid when it starts. If the rule were
/// checked outside the transaction, both would succeed and the asset would have no valid copy.
#[test]
fn h6_two_replicas_trashed_at_once_never_leave_the_asset_without_a_valid_copy() {
    let w = disk_world();
    let second = add_disk(&w);
    for round in 0..12u8 {
        w.upload(&format!("a{round}.bin"), &data(3000, round), 0);
        w.drive(2);
        let first_copy = w
            .objects()
            .into_iter()
            .find(|o| {
                o.provider_id == w.cat.provider
                    && o.state == ObjectState::Present
                    && !o.intent_marker.is_empty()
                    && !w
                        .objects()
                        .iter()
                        .any(|x| x.asset_id == o.asset_id && x.provider_id == second)
            })
            .expect("a copy that is not replicated yet");
        let dir = w.work.path().join(format!("tmp{round}"));
        std::fs::create_dir_all(&dir).unwrap();
        w.engine
            .enqueue_replication(&w.env(), first_copy.storage_object_id, second, dir, 0)
            .unwrap();
        w.drive(2);
        let copies: Vec<StorageObjectId> = w
            .objects()
            .into_iter()
            .filter(|o| o.asset_id == first_copy.asset_id)
            .map(|o| o.storage_object_id)
            .collect();
        assert_eq!(copies.len(), 2, "round {round}");

        let barrier = Barrier::new(2);
        let results: Vec<Result<_, DeleteError>> = std::thread::scope(|s| {
            let hs: Vec<_> = copies
                .iter()
                .map(|c| {
                    let (w, b, c) = (&w, &barrier, *c);
                    s.spawn(move || {
                        b.wait();
                        block_on(trash_storage_object(
                            &deps(w),
                            c,
                            Confirmation::Confirmed,
                            ctx(),
                        ))
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let ok = results.iter().filter(|r| r.is_ok()).count();
        assert!(
            ok <= 1,
            "round {round}: both copies were trashed with a plain confirmation: {results:?}"
        );
        let valid = w
            .objects()
            .into_iter()
            .filter(|o| o.asset_id == first_copy.asset_id && o.is_valid_copy())
            .count();
        assert!(valid >= 1, "round {round}: no valid copy is left");
        for r in &results {
            if let Err(e) = r {
                assert!(
                    matches!(
                        e,
                        DeleteError::ConfirmationRequired {
                            removes_last_valid_copy: true
                        } | DeleteError::Busy
                    ),
                    "round {round}: {e:?}"
                );
            }
        }
    }
}

/// A damaged catalog file must be refused with an error, never opened as an empty catalog and never
/// a panic. A silent empty catalog would hide every file the user has.
#[test]
fn h6b_a_damaged_catalog_file_is_refused_and_left_untouched() {
    let dir = TestDir::new("pcs-h6-db");
    let db = dir.path().join("catalog.db");
    {
        let (store, _) = SqliteStore::open(&db, 1).unwrap();
        drop(store);
    }
    let good = std::fs::read(&db).unwrap();
    assert!(good.len() > 4096, "a real SQLite file");

    let variants: Vec<(&str, Vec<u8>)> = vec![
        ("garbage", vec![0xAB; 20_000]),
        ("zero length", Vec::new()),
        ("truncated header", good[..60].to_vec()),
        ("truncated body", good[..good.len() / 2].to_vec()),
        ("first page overwritten", {
            let mut v = good.clone();
            v[..100].fill(0xFF);
            v
        }),
    ];
    for (name, bytes) in variants {
        let f = dir.path().join(format!("{name}.db").replace(' ', "_"));
        std::fs::write(&f, &bytes).unwrap();
        let before = std::fs::read(&f).unwrap();
        let r = std::panic::catch_unwind(|| SqliteStore::open(&f, 1).map(|_| ()));
        let opened = r.unwrap_or_else(|_| panic!("{name}: opening a damaged file panicked"));
        if bytes.is_empty() {
            // An empty file is a new database, which is a legitimate state.
            assert!(opened.is_ok(), "{name}: {opened:?}");
        } else {
            assert!(
                opened.is_err(),
                "{name}: a damaged catalog was opened as if it were fine"
            );
            assert_eq!(
                std::fs::read(&f).unwrap(),
                before,
                "{name}: the damaged file must not be modified"
            );
        }
    }
}
