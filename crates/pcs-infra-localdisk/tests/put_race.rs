//! M3.0 (decision E-10): `put` never replaces an existing object or sidecar, even when another
//! process creates one between the existence check and the commit step. Same method as
//! restore_race.rs: a hook creates the file at a named point, so the interleaving is deterministic.
mod common;

use common::*;
use pcs_infra_localdisk::LocalDiskConfig;
use pcs_ports::*;
use pcs_testkit::{block_on, TestDir};
use std::sync::Arc;

fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn a_foreign_object_created_before_the_commit_is_never_replaced() {
    let dir = TestDir::new("ld-putrace-obj");
    let hooks = Arc::new(RaceHooks::default());
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let data = pattern(200_000, 1);
    let req = put_req(&dir, 1, &data, "mine");
    // The path the object id maps to, before anything is stored.
    let loc = pcs_infra_localdisk::locator::Locator::Managed(oid(1).as_bytes()).encode();
    let target = object_path(p.root(), &loc);
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    hooks.arm_race("ld.put.publish", target.clone(), b"FOREIGN OBJECT");

    let r = block_on(p.put(req, ctx("put")));
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(
        std::fs::read(&target).unwrap(),
        b"FOREIGN OBJECT",
        "the other file is unchanged"
    );
    assert_eq!(
        names_in(target.parent().unwrap()),
        vec![target.file_name().unwrap().to_string_lossy().into_owned()],
        "our sidecar was removed, nothing else is left"
    );
    assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new());
    assert!(block_on(p.find_by_marker("mine".into(), ctx("f")))
        .unwrap()
        .is_empty());
}

#[test]
fn a_foreign_sidecar_created_before_the_commit_is_never_replaced() {
    let dir = TestDir::new("ld-putrace-meta");
    let hooks = Arc::new(RaceHooks::default());
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let loc = pcs_infra_localdisk::locator::Locator::Managed(oid(2).as_bytes()).encode();
    let obj = object_path(p.root(), &loc);
    let sidecar = obj.with_extension("meta.pcs");
    std::fs::create_dir_all(obj.parent().unwrap()).unwrap();
    hooks.arm_race(
        "ld.put.sidecar.publish",
        sidecar.clone(),
        b"FOREIGN SIDECAR",
    );

    let r = block_on(p.put(put_req(&dir, 2, b"payload", "mine"), ctx("put")));
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(
        std::fs::read(&sidecar).unwrap(),
        b"FOREIGN SIDECAR",
        "unchanged"
    );
    assert!(
        !obj.exists(),
        "no object was published under someone else's sidecar"
    );
    assert_eq!(tmp_leftovers(p.root()), Vec::<String>::new());
}

#[test]
fn the_same_id_is_free_again_after_the_other_file_is_gone() {
    let dir = TestDir::new("ld-putrace-retry");
    let hooks = Arc::new(RaceHooks::default());
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let data = pattern(5000, 3);
    let loc = pcs_infra_localdisk::locator::Locator::Managed(oid(3).as_bytes()).encode();
    let obj = object_path(p.root(), &loc);
    std::fs::create_dir_all(obj.parent().unwrap()).unwrap();
    hooks.arm_race("ld.put.publish", obj.clone(), b"x");
    assert!(block_on(p.put(put_req(&dir, 3, &data, "mine"), ctx("put"))).is_err());
    std::fs::remove_file(&obj).unwrap();
    let (stored, _, hash) = put_ok(&p, put_req(&dir, 3, &data, "mine"));
    assert_eq!(stored, loc);
    assert_eq!(hash, sha256(&data));
    assert_eq!(
        block_on(p.find_by_marker("mine".into(), ctx("f")))
            .unwrap()
            .len(),
        1
    );
}
