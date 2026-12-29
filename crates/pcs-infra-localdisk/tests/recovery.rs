//! Crash simulation and recovery on the managed root: L-11 and AT-8 (put steps).
//! Trash steps are added in M2.4 (T-11).
mod common;

use common::*;
use pcs_infra_localdisk::{LocalDiskConfig, NoHooks};
use pcs_ports::*;
use pcs_testkit::{block_on, ScriptedFailpoints, TestDir};
use std::sync::Arc;

/// Every put failpoint in order, and whether the object is committed when the crash happens.
const PUT_POINTS: [(&str, bool); 6] = [
    ("ld.put.after_temp_write", false),
    ("ld.put.after_temp_fsync", false),
    ("ld.put.after_sidecar", false),
    ("ld.put.before_commit", false),
    // The object is published (a hard link) but its temporary name is not removed yet.
    ("ld.put.after_link", true),
    ("ld.put.after_commit", true),
];

#[test]
fn put_reaches_every_failpoint_in_order() {
    let dir = TestDir::new("ld-fp-order");
    let p = open_managed(&dir);
    let fp = Arc::new(ScriptedFailpoints::crash_at(&[]));
    let c = ctx("p").with_failpoints(fp.clone());
    block_on(p.put(put_req(&dir, 1, b"x", "m"), c)).unwrap();
    let expected: Vec<&str> = PUT_POINTS.iter().map(|(n, _)| *n).collect();
    assert_eq!(fp.hits(), expected);
}

#[test]
fn l11_at8_crash_at_each_put_step_then_recover() {
    for (point, committed) in PUT_POINTS {
        let dir = TestDir::new("ld-l11");
        let root = managed_root(&dir);
        let p = open_managed(&dir);
        let (base_loc, _, base_hash) = put_ok(&p, put_req(&dir, 1, b"baseline", "base"));
        let data = pattern(2 * 1024 * 1024 + 3, 9);
        let c = ctx("crash").with_failpoints(Arc::new(ScriptedFailpoints::crash_at(&[point])));
        let r = block_on(p.put(put_req(&dir, 2, &data, "crash"), c));
        assert_eq!(r, Err(ProviderError::SimulatedCrash(point)));
        drop(p); // the "process" dies; no cleanup runs

        let (p, report) = open_with(&root, LocalDiskConfig::default(), Arc::new(NoHooks));
        assert_eq!(tmp_leftovers(&root), Vec::<String>::new(), "{point}");
        let found = block_on(p.find_by_marker("crash".into(), ctx("f"))).unwrap();
        let listed = list_all(&p, 10);
        if committed {
            // A crash right after the link leaves the `.part` name, which recovery removes.
            // The committed object is a separate name for the same data and is kept.
            assert_eq!(
                report.removed_temp_files,
                usize::from(point == "ld.put.after_link"),
                "{point}"
            );
            assert_eq!(report.removed_uncommitted_sidecars, 0, "{point}");
            assert_eq!(found.len(), 1, "{point}: complete object visible");
            let temp = dir.path().join("back.tmp");
            let got = get_to(&p, &found[0].locator, &temp).unwrap();
            assert_eq!(std::fs::read(&temp).unwrap(), data, "{point}");
            assert_eq!(got.payload_hash, sha256(&data));
            assert_eq!(listed.len(), 2);
            // Never overwritten by a retry.
            let again = block_on(p.put(put_req(&dir, 2, b"other", "crash2"), ctx("again")));
            assert!(
                matches!(again, Err(ProviderError::Collision(_))),
                "{again:?}"
            );
        } else {
            assert_eq!(report.removed_temp_files, 1, "{point}: the .part file");
            let sidecar_written =
                point == "ld.put.after_sidecar" || point == "ld.put.before_commit";
            assert_eq!(
                report.removed_uncommitted_sidecars,
                usize::from(sidecar_written),
                "{point}"
            );
            assert!(found.is_empty(), "{point}: nothing visible");
            assert_eq!(listed.len(), 1, "{point}");
            // Only the baseline's two files remain under objects/.
            assert_eq!(object_files(&root).len(), 2, "{point}");
            // The id is free again: a retry after reconciliation succeeds.
            let (_, size, hash) = put_ok(&p, put_req(&dir, 2, &data, "crash"));
            assert_eq!((size, hash), (data.len() as u64, sha256(&data)));
        }
        assert!(report.orphan_objects.is_empty(), "{point}");
        let v = block_on(p.verify(base_loc, VerifyLevel::Hash, ctx("v"))).unwrap();
        assert_eq!(
            v.payload_hash,
            Some(base_hash),
            "{point}: baseline untouched"
        );
    }
}

#[test]
fn recovery_reports_orphan_objects_and_never_removes_them() {
    let dir = TestDir::new("ld-orphan");
    let root = managed_root(&dir);
    let p = open_managed(&dir);
    let (loc, _, _) = put_ok(&p, put_req(&dir, 1, b"payload", "m"));
    drop(p);
    let obj = object_path(&root, &loc);
    let sidecar = obj.with_extension("meta.pcs");
    assert!(sidecar.exists(), "{}", sidecar.display());
    std::fs::remove_file(&sidecar).unwrap();

    for _ in 0..2 {
        let (p, report) = open_with(&root, LocalDiskConfig::default(), Arc::new(NoHooks));
        assert_eq!(report.orphan_objects.len(), 1);
        assert_eq!(std::fs::read(&obj).unwrap(), b"payload", "kept");
        // Still readable, but not findable by marker (its marker was in the lost sidecar).
        let m = block_on(p.object_metadata(loc.clone(), ctx("m"))).unwrap();
        assert_eq!(m.marker, None);
        assert!(block_on(p.find_by_marker("m".into(), ctx("f")))
            .unwrap()
            .is_empty());
    }
}
