//! HD-3 (M3.6): import of a large synthetic tree, timed. **A first measurement, not an acceptance
//! threshold.** It carries the M2 risk "no scale test of the importer". Ignored by default; run in
//! release with `--ignored --nocapture`. The tree is created in a temporary folder that the test
//! removes itself. Each file holds 64 distinct bytes, so every file has its own hash.
mod common;

use common::*;
use pcs_application::import::RescanMode;
use pcs_testkit::TestDir;
use std::time::Instant;

fn build(files: usize) -> TestDir {
    let src = TestDir::new("pcs-it-tree");
    let per_dir = 100;
    let dirs = files.div_ceil(per_dir);
    for d in 0..dirs {
        let dir = src.path().join(format!("d{d:04}"));
        std::fs::create_dir_all(&dir).unwrap();
        for f in 0..per_dir.min(files - d * per_dir) {
            let n = (d * per_dir + f) as u64;
            let mut bytes = [0u8; 64];
            for (i, b) in bytes.iter_mut().enumerate() {
                *b = (n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> ((i % 8) * 8)) as u8 ^ i as u8;
            }
            bytes[..8].copy_from_slice(&n.to_le_bytes());
            std::fs::write(dir.join(format!("f{f:03}.dat")), bytes).unwrap();
        }
    }
    src
}

fn measure(files: usize) {
    let t = Instant::now();
    let src = build(files);
    println!(
        "{files} files: build the tree {:.1} s",
        t.elapsed().as_secs_f64()
    );
    let e = env_in(src);
    let mut deps = e.deps();
    deps.page_size = 500;

    let t = Instant::now();
    let r = e.try_import(&deps, RescanMode::Fast).unwrap();
    let first = t.elapsed().as_secs_f64();
    println!(
        "{files} files: first import {first:.1} s ({:.0} files/s), imported={}, folders={}, unplaced={}, issues={}",
        files as f64 / first,
        r.imported,
        r.folders_created,
        r.unplaced,
        r.issues.len()
    );
    assert_eq!(r.imported, files, "{:?}", r.issues);

    let t = Instant::now();
    let r = e.try_import(&deps, RescanMode::Fast).unwrap();
    let again = t.elapsed().as_secs_f64();
    println!(
        "{files} files: fast rescan of the unchanged tree {again:.1} s ({:.0} files/s), unchanged={}",
        files as f64 / again,
        r.metadata_unchanged
    );
    assert_eq!((r.imported, r.metadata_unchanged), (0, files));

    let t = Instant::now();
    let r = e.try_import(&deps, RescanMode::Deep).unwrap();
    let deep = t.elapsed().as_secs_f64();
    println!(
        "{files} files: deep rescan (every file re-hashed) {deep:.1} s ({:.0} files/s), verified={}",
        files as f64 / deep,
        r.content_verified
    );
    assert_eq!(r.content_verified, files);
}

#[test]
#[ignore = "measurement for HD-3; run in release with --nocapture"]
fn hd3_import_of_10k_files() {
    measure(10_000);
}

#[test]
#[ignore = "measurement for HD-3; run in release with --nocapture"]
fn hd3_import_of_100k_files() {
    measure(100_000);
}
