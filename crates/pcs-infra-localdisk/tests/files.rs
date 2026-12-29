//! `LocalDiskFiles` (the `LocalFiles` port, M3.0): hashing, length, no-replace publication, removal.
mod common;

use common::*;
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskFiles, NoHooks};
use pcs_ports::*;
use pcs_testkit::{block_on, poll_once, CountingWaker, TestDir};
use std::path::Path;
use std::sync::Arc;

fn files() -> LocalDiskFiles {
    LocalDiskFiles::new(&LocalDiskConfig::default(), Arc::new(NoHooks))
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn hash_file_matches_an_independent_sha256_for_several_sizes() {
    let dir = TestDir::new("ld-files-hash");
    let f = files();
    // FIPS 180-2 vector, an empty file, a multi-chunk file that is not a multiple of the chunk size.
    for (name, data) in [
        ("abc", b"abc".to_vec()),
        ("empty", Vec::new()),
        ("big", pattern(3 * 1024 * 1024 + 7, 9)),
    ] {
        let p = dir.write(name, &data);
        let d = block_on(f.hash_file(p, ctx("h"))).unwrap();
        assert_eq!(d.size, data.len() as u64, "{name}");
        assert_eq!(d.hash, sha256(&data), "{name}");
        assert_eq!(
            f.file_len(&dir.path().join(name)).unwrap(),
            data.len() as u64
        );
    }
    assert_eq!(
        block_on(f.hash_file(dir.path().join("abc"), ctx("h")))
            .unwrap()
            .hash
            .to_hex(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn missing_files_and_directories_are_not_found() {
    let dir = TestDir::new("ld-files-missing");
    let f = files();
    std::fs::create_dir(dir.path().join("d")).unwrap();
    for p in [dir.path().join("nope"), dir.path().join("d")] {
        assert_eq!(
            block_on(f.hash_file(p.clone(), ctx("h"))),
            Err(ProviderError::NotFound)
        );
        assert_eq!(f.file_len(&p), Err(ProviderError::NotFound));
    }
}

#[test]
fn hash_file_honors_cancellation_before_and_during_the_read() {
    let dir = TestDir::new("ld-files-cancel");
    let p = dir.write("big.bin", &pattern(3 * 1024 * 1024, 2));
    // Before start.
    let c = ctx("c");
    c.cancel.cancel();
    assert_eq!(
        block_on(files().hash_file(p.clone(), c)),
        Err(ProviderError::Cancelled)
    );

    // During the read: paused before chunk 2, then cancelled, then released.
    let hooks = TestHooks::new();
    hooks.pause_before_chunk(2);
    let f = LocalDiskFiles::new(&LocalDiskConfig::default(), hooks.clone());
    let c = ctx("c");
    let token = c.cancel.clone();
    let mut fut = f.hash_file(p, c);
    let w = CountingWaker::new();
    assert!(poll_once(&mut fut, &w).is_pending());
    hooks.wait_reached();
    token.cancel();
    hooks.release();
    assert_eq!(block_on(fut), Err(ProviderError::Cancelled));
    assert_eq!(hooks.chunks(), 2, "stopped at the next chunk boundary");
}

#[test]
fn dropping_the_hash_future_cancels_the_work() {
    let dir = TestDir::new("ld-files-drop");
    let p = dir.write("big.bin", &pattern(3 * 1024 * 1024, 2));
    let hooks = TestHooks::new();
    hooks.pause_before_chunk(2);
    let f = LocalDiskFiles::new(&LocalDiskConfig::default(), hooks.clone());
    let mut fut = f.hash_file(p, ctx("c"));
    let w = CountingWaker::new();
    assert!(poll_once(&mut fut, &w).is_pending());
    hooks.wait_reached();
    drop(fut);
    hooks.release();
    f.pool().wait_idle();
    assert_eq!(hooks.chunks(), 2, "the worker stopped after the drop");
}

#[test]
fn publish_moves_the_file_and_never_replaces_an_existing_target() {
    let dir = TestDir::new("ld-files-publish");
    let f = files();
    let from = dir.write("a.part", b"new content");
    let to = dir.path().join("a.txt");
    f.publish_no_replace(&from, &to).unwrap();
    assert!(!from.exists());
    assert_eq!(std::fs::read(&to).unwrap(), b"new content");

    // Occupied target: Collision, both files unchanged.
    let from2 = dir.write("b.part", b"other");
    let r = f.publish_no_replace(&from2, &to);
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(std::fs::read(&to).unwrap(), b"new content");
    assert_eq!(std::fs::read(&from2).unwrap(), b"other");

    // Missing source, missing target directory.
    assert_eq!(
        f.publish_no_replace(&dir.path().join("none"), &dir.path().join("x")),
        Err(ProviderError::NotFound)
    );
    assert_eq!(
        f.publish_no_replace(&from2, &dir.path().join("no-dir").join("x")),
        Err(ProviderError::NotFound)
    );
    assert_eq!(
        std::fs::read(&from2).unwrap(),
        b"other",
        "source untouched by failed publishes"
    );
}

#[test]
fn publish_race_never_replaces_a_file_created_after_the_check() {
    let dir = TestDir::new("ld-files-race");
    let hooks = Arc::new(RaceHooks::default());
    let f = LocalDiskFiles::new(&LocalDiskConfig::default(), hooks.clone());
    let from = dir.write("a.part", b"mine");
    let to = dir.path().join("a.txt");
    hooks.arm_race("ld.files.publish", to.clone(), b"THEIRS");
    let r = f.publish_no_replace(&from, &to);
    assert!(matches!(r, Err(ProviderError::Collision(_))), "{r:?}");
    assert_eq!(
        std::fs::read(&to).unwrap(),
        b"THEIRS",
        "the other process's file is unchanged"
    );
    assert_eq!(
        std::fs::read(&from).unwrap(),
        b"mine",
        "the source is still there"
    );
    assert_eq!(
        names_in(dir.path()),
        vec!["a.part".to_string(), "a.txt".to_string()]
    );
}

#[test]
fn a_failed_source_removal_undoes_the_publication() {
    let dir = TestDir::new("ld-files-undo");
    let hooks = Arc::new(RaceHooks::default());
    let f = LocalDiskFiles::new(&LocalDiskConfig::default(), hooks.clone());
    let from = dir.write("a.part", b"mine");
    let to = dir.path().join("a.txt");
    hooks.fail_once("ld.files.remove_source");
    let r = f.publish_no_replace(&from, &to);
    assert!(matches!(r, Err(ProviderError::Io(_))), "{r:?}");
    assert!(!to.exists(), "the link this call made was removed again");
    assert_eq!(std::fs::read(&from).unwrap(), b"mine");
    // And the retry works.
    f.publish_no_replace(&from, &to).unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"mine");
}

#[test]
fn remove_file_is_idempotent() {
    let dir = TestDir::new("ld-files-remove");
    let f = files();
    let p = dir.write("x", b"1");
    f.remove_file(&p).unwrap();
    assert!(!p.exists());
    f.remove_file(&p).unwrap();
    f.remove_file(&dir.path().join("never-existed")).unwrap();
}
