//! Local Disk managed root: contract suite (core part), L-1..L-7, L-9, L-10, L-13, L-14, root safety
//! and CF-7. L-8 and L-12 are unit tests in `locator.rs` and `stream.rs`.
mod common;

use common::*;
use pcs_domain::enums::ProviderType;
use pcs_infra_localdisk::provider::{ROOT_MARKER, TMP_DIR};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind};
use pcs_ports::*;
use pcs_testkit::contract::{self, Seed};
use pcs_testkit::{block_on, TestDir};
use std::io::ErrorKind;
use std::sync::Arc;

#[test]
fn at2_contract_suite_core_on_managed_root() {
    // The trash section of the suite runs from M2.4, when Local Disk trash exists.
    let dir = TestDir::new("ld-contract");
    let p = open_managed(&dir);
    contract::run_core(&p, Seed::ViaPut);
}

#[test]
fn l1_l2_round_trip_with_independent_hash() {
    let dir = TestDir::new("ld-l1");
    let p = open_managed(&dir);
    // Multi-chunk, not a multiple of the chunk size, plus the empty object.
    for (n, len) in [(1u8, 3 * 1024 * 1024 + 5), (2, 0), (3, 1)] {
        let data = pattern(len, n);
        let (loc, size, hash) = put_ok(&p, put_req(&dir, n, &data, "m"));
        assert_eq!(size, len as u64, "L-1 stored size");
        assert_eq!(
            hash,
            sha256(&data),
            "L-2 put hash equals independent SHA-256"
        );
        let temp = dir.path().join(format!("get-{n}.tmp"));
        let got = get_to(&p, &loc, &temp).unwrap();
        assert_eq!(std::fs::read(&temp).unwrap(), data, "L-1 bytes");
        assert_eq!(got.size, len as u64);
        assert_eq!(got.payload_hash, hash, "L-1 get hash");
    }
}

#[test]
fn l3_same_object_id_collides_and_keeps_the_original() {
    let dir = TestDir::new("ld-l3");
    let p = open_managed(&dir);
    let (loc, _, hash) = put_ok(&p, put_req(&dir, 1, b"original", "a"));
    let second = block_on(p.put(put_req(&dir, 1, b"replacement!", "b"), ctx("dup")));
    assert!(
        matches!(second, Err(ProviderError::Collision(_))),
        "{second:?}"
    );
    let v = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx("v"))).unwrap();
    assert_eq!(v.payload_hash, Some(hash), "original untouched");
    assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new());
    let found = block_on(p.find_by_marker("a".into(), ctx("f"))).unwrap();
    assert_eq!(found.len(), 1);
    assert!(block_on(p.find_by_marker("b".into(), ctx("f")))
        .unwrap()
        .is_empty());
}

#[test]
fn l4_get_writes_only_the_callers_temp_path() {
    let dir = TestDir::new("ld-l4");
    let p = open_managed(&dir);
    let (loc, _, _) = put_ok(&p, put_req(&dir, 1, b"photo bytes", "m"));
    let out = TestDir::new("ld-l4-out");
    let temp = out.path().join("photo.jpg.pcs-part");
    let final_path = out.path().join("photo.jpg");
    get_to(&p, &loc, &temp).unwrap();
    let names: Vec<_> = std::fs::read_dir(out.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("photo.jpg.pcs-part")]);
    assert!(
        !final_path.exists(),
        "the provider never creates the final path"
    );

    // An unknown object: NotFound and no temp file created.
    let missing = Locator::Managed([0xEE; 16]).encode();
    let temp2 = out.path().join("missing.part");
    assert_eq!(get_to(&p, &missing, &temp2), Err(ProviderError::NotFound));
    assert!(!temp2.exists());
}

use pcs_infra_localdisk::locator::Locator;

#[test]
fn l5_verify_size_and_hash_detects_a_flipped_byte() {
    let dir = TestDir::new("ld-l5");
    let p = open_managed(&dir);
    let data = pattern(200_000, 5);
    let (loc, _, hash) = put_ok(&p, put_req(&dir, 1, &data, "m"));

    let s = block_on(p.verify(loc.clone(), VerifyLevel::Size, ctx("s"))).unwrap();
    assert!(s.exists);
    assert_eq!(s.size, Some(data.len() as u64));
    assert_eq!(s.payload_hash, None, "size level does not hash");
    let h = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx("h"))).unwrap();
    assert_eq!(h.payload_hash, Some(hash));

    let path = object_path(p.root(), &loc);
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[123_456] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    let s2 = block_on(p.verify(loc.clone(), VerifyLevel::Size, ctx("s2"))).unwrap();
    assert_eq!(s2.size, Some(data.len() as u64), "size alone cannot see it");
    let h2 = block_on(p.verify(loc, VerifyLevel::Hash, ctx("h2"))).unwrap();
    assert_ne!(h2.payload_hash, Some(hash), "hash verification fails");
    assert_eq!(h2.payload_hash, Some(sha256(&bytes)));

    let gone = Locator::Managed([0xEE; 16]).encode();
    let r = block_on(p.verify(gone, VerifyLevel::Hash, ctx("gone"))).unwrap();
    assert!(!r.exists);
}

#[test]
fn l6_find_by_marker_returns_committed_objects_only() {
    let dir = TestDir::new("ld-l6");
    let p = open_managed(&dir);
    put_ok(&p, put_req(&dir, 1, b"committed", "m-ok"));
    // Interrupted puts leave a `.part` file, or a sidecar without an object (no recovery yet).
    for (n, marker, point) in [
        (2u8, "m-part", "ld.put.after_temp_fsync"),
        (3, "m-sidecar", "ld.put.before_commit"),
    ] {
        let c =
            ctx("crash").with_failpoints(Arc::new(pcs_testkit::ScriptedFailpoints::crash_at(&[
                point,
            ])));
        let r = block_on(p.put(put_req(&dir, n, b"never visible", marker), c));
        assert_eq!(r, Err(ProviderError::SimulatedCrash(point)));
    }
    assert!(!tmp_leftovers(p.root()).is_empty(), "leftovers exist");
    let ok = block_on(p.find_by_marker("m-ok".into(), ctx("f"))).unwrap();
    assert_eq!(ok.len(), 1);
    assert_eq!(ok[0].marker.as_deref(), Some("m-ok"));
    for m in ["m-part", "m-sidecar"] {
        assert!(
            block_on(p.find_by_marker(m.into(), ctx("f")))
                .unwrap()
                .is_empty(),
            "{m} must not be findable"
        );
    }
    // A committed object whose size no longer matches its sidecar is not reported as stored.
    let (loc, _, _) = put_ok(&p, put_req(&dir, 4, b"will be truncated", "m-trunc"));
    std::fs::write(object_path(p.root(), &loc), b"short").unwrap();
    assert!(block_on(p.find_by_marker("m-trunc".into(), ctx("f")))
        .unwrap()
        .is_empty());
}

#[test]
fn l7_listing_paginates_with_a_stable_cursor() {
    let dir = TestDir::new("ld-l7");
    let p = open_managed(&dir);
    let mut expected = Vec::new();
    for n in 1..=7u8 {
        expected.push(put_ok(&p, put_req(&dir, n, &pattern(10 + n as usize, n), "m")).0);
    }
    for limit in [1, 3, 7, 100] {
        let all = list_all(&p, limit);
        let locs: Vec<_> = all.iter().map(|m| m.locator.clone()).collect();
        assert_eq!(
            locs, expected,
            "limit {limit}: every object once, in id order"
        );
        for (m, n) in all.iter().zip(1..=7usize) {
            assert_eq!(m.size, 10 + n as u64);
            assert_eq!(m.marker.as_deref(), Some("m"));
        }
    }
    let first = block_on(p.list_objects(
        ListRequest {
            cursor: None,
            limit: 3,
        },
        ctx("l"),
    ))
    .unwrap();
    // Inserting objects after the cursor position does not repeat earlier items.
    put_ok(&p, put_req(&dir, 0, b"sorts first", "m"));
    let second = block_on(p.list_objects(
        ListRequest {
            cursor: first.next.clone(),
            limit: 3,
        },
        ctx("l"),
    ))
    .unwrap();
    assert_eq!(second.items[0].locator, expected[3]);
    let bad = block_on(p.list_objects(
        ListRequest {
            cursor: Some(ProviderCursor("not-a-cursor".into())),
            limit: 3,
        },
        ctx("l"),
    ));
    assert!(bad.is_err());
}

#[test]
fn l9_capabilities_and_descriptor_are_explicit() {
    let dir = TestDir::new("ld-l9");
    let p = open_managed(&dir);
    let c = block_on(p.capabilities()).unwrap();
    assert!(c.put);
    assert_eq!(c.max_object_size, None, "unknown, not assumed");
    assert!(!c.range_get && !c.resumable_put && !c.resumable_get, "O-4");
    assert!(c.list_objects && c.find_by_marker);
    assert_eq!(c.provider_content_hash, Some("SHA-256"));
    assert_eq!(c.free_space, None);
    // M2.3: trash is not implemented yet and is declared false. M2.4 switches it on (L-9 complete).
    assert!(!c.trash);
    let d = p.descriptor();
    assert_eq!(d.provider_type, ProviderType::LocalDisk);
    assert_eq!(d.locator_version, 1);
    assert_eq!(d.kind, "local-disk-managed");
}

#[test]
fn l10_disk_full_leaves_nothing_visible() {
    for (point, nth) in [("ld.put.write", 2), ("ld.put.create", 1)] {
        let dir = TestDir::new("ld-l10");
        let hooks = TestHooks::new();
        hooks.fail_at(point, nth, ErrorKind::StorageFull);
        let (p, _) = open_with(&managed_root(&dir), LocalDiskConfig::default(), hooks);
        let data = pattern(3 * 1024 * 1024, 1);
        let r = block_on(p.put(put_req(&dir, 1, &data, "full"), ctx("full")));
        assert!(
            matches!(r, Err(ProviderError::InsufficientSpace { .. })),
            "{point}: {r:?}"
        );
        assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new(), "{point}");
        assert_eq!(object_files(p.root()), Vec::<String>::new(), "{point}");
        assert!(block_on(p.find_by_marker("full".into(), ctx("f")))
            .unwrap()
            .is_empty());
    }
    // Disk full while downloading: the partial temp file is removed.
    let dir = TestDir::new("ld-l10-get");
    let hooks = TestHooks::new();
    hooks.fail_at("ld.get.write", 2, ErrorKind::StorageFull);
    let (p, _) = open_with(&managed_root(&dir), LocalDiskConfig::default(), hooks);
    let (loc, _, _) = put_ok(&p, put_req(&dir, 1, &pattern(3 * 1024 * 1024, 2), "g"));
    let temp = dir.path().join("dl.part");
    let r = get_to(&p, &loc, &temp);
    assert!(
        matches!(r, Err(ProviderError::InsufficientSpace { .. })),
        "{r:?}"
    );
    assert!(!temp.exists(), "no partial file that could look complete");
}

#[test]
fn l13_source_size_mismatch_is_permanent_and_invisible() {
    let dir = TestDir::new("ld-l13");
    let p = open_managed(&dir);
    let data = pattern(5000, 3);
    for (n, expected) in [(1u8, 5001u64), (2, 4999), (3, 0)] {
        let mut req = put_req(&dir, n, &data, "size");
        req.expected_size = expected;
        let r = block_on(p.put(req, ctx("size")));
        assert!(
            matches!(r, Err(ProviderError::Permanent(_))),
            "expected {expected}: {r:?}"
        );
    }
    assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new());
    assert_eq!(object_files(p.root()), Vec::<String>::new());
    assert!(list_all(&p, 10).is_empty());
}

#[test]
fn l14_concurrent_puts_stay_within_the_worker_bound() {
    let dir = TestDir::new("ld-l14");
    let cfg = LocalDiskConfig {
        workers: 2,
        queue_capacity: 64,
        chunk: 4096,
    };
    let (p, _) = open_with(&managed_root(&dir), cfg, Arc::new(NoHooks));
    let reqs: Vec<_> = (1..=12u8)
        .map(|n| put_req(&dir, n, &pattern(256 * 1024, n), "c"))
        .collect();
    let results: Vec<_> = std::thread::scope(|s| {
        let handles: Vec<_> = reqs
            .into_iter()
            .map(|req| {
                let p = &p;
                s.spawn(move || block_on(p.put(req, ctx("c"))))
            })
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    for r in &results {
        assert!(matches!(r, Ok(PutOutcome::Stored { .. })), "{r:?}");
    }
    let max = p.pool().max_active();
    assert!((1..=2).contains(&max), "max active workers {max}");
    assert_eq!(list_all(&p, 5).len(), 12);
    assert_eq!(
        block_on(p.find_by_marker("c".into(), ctx("f")))
            .unwrap()
            .len(),
        12
    );
}

#[test]
fn managed_root_refuses_foreign_folders_and_occupied_reserved_names() {
    // A non-empty folder that is not a PCS root is refused and left untouched.
    let dir = TestDir::new("ld-root");
    dir.write("photos/a.jpg", b"user data");
    let r = LocalDiskProvider::open(
        dir.path(),
        RootKind::Managed,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    );
    assert!(matches!(r, Err(ProviderError::Permanent(_))));
    assert!(!dir.path().join(ROOT_MARKER).exists());
    assert!(!dir.path().join(TMP_DIR).exists());

    // A reserved name occupied by something PCS did not create: refused, nothing changed.
    let dir2 = TestDir::new("ld-root2");
    let root = managed_root(&dir2);
    drop(open_with(
        &root,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    ));
    let tmp = root.join(TMP_DIR);
    for e in std::fs::read_dir(&tmp).unwrap() {
        std::fs::remove_file(e.unwrap().path()).unwrap();
    }
    std::fs::write(tmp.join("someone-elses.txt"), b"keep").unwrap();
    let r = LocalDiskProvider::open(
        &root,
        RootKind::Managed,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    );
    assert!(matches!(r, Err(ProviderError::Permanent(_))), "{r:?}");
    assert_eq!(
        std::fs::read(tmp.join("someone-elses.txt")).unwrap(),
        b"keep"
    );

    // Reopening a valid root works and changes nothing.
    let dir3 = TestDir::new("ld-root3");
    let p = open_managed(&dir3);
    let (loc, _, _) = put_ok(&p, put_req(&dir3, 1, b"x", "m"));
    let root3 = p.root().to_path_buf();
    drop(p);
    let (p, report) = open_with(&root3, LocalDiskConfig::default(), Arc::new(NoHooks));
    assert_eq!(report, Default::default());
    assert!(
        block_on(p.verify(loc, VerifyLevel::Size, ctx("v")))
            .unwrap()
            .exists
    );
}

#[test]
fn put_is_unsupported_on_a_user_directory_root() {
    let dir = TestDir::new("ld-user");
    dir.write("a.txt", b"mine");
    let (p, _) = LocalDiskProvider::open(
        dir.path(),
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    )
    .unwrap();
    let r = block_on(p.put(put_req(&dir, 1, b"x", "m"), ctx("p")));
    assert!(matches!(r, Err(ProviderError::Unsupported(_))), "{r:?}");
    assert!(!block_on(p.capabilities()).unwrap().put);
    assert_eq!(std::fs::read(dir.path().join("a.txt")).unwrap(), b"mine");
    // A managed locator is not valid on a user directory.
    assert!(p
        .validate_locator(&Locator::Managed([1; 16]).encode())
        .is_err());
}

#[test]
fn cf7_vendored_case_folding_data_matches_the_pinned_sha256() {
    use pcs_domain::casefold::{CASE_FOLDING_DATA, CASE_FOLDING_SHA256};
    assert_eq!(
        sha256(CASE_FOLDING_DATA.as_bytes()).to_hex(),
        CASE_FOLDING_SHA256
    );
}
