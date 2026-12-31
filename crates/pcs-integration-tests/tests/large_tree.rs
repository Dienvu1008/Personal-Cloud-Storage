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

// ------------------------------------------------------------------ M3.8: where does the time go

use common::timed::{Sample, Timed};
use pcs_infra_localdisk::locator::Locator;
use pcs_ports::*;
use pcs_testkit::block_on;

fn sums(s: &[Sample]) -> (usize, f64, f64, f64) {
    let n = s.len();
    let (mut w, mut h, mut t) = (0.0, 0.0, 0.0);
    for x in s {
        w += x.wait.as_secs_f64();
        h += x.hold.as_secs_f64();
        t += x.tail.as_secs_f64();
    }
    (n, w, h, t)
}

fn report(label: &str, wall: f64, timed: &Timed<'_>, files: usize) {
    let w = std::mem::take(&mut *timed.writes.lock().unwrap());
    let r = std::mem::take(&mut *timed.reads.lock().unwrap());
    let (wn, ww, wh, wt) = sums(&w);
    let (rn, rw, rh, rt) = sums(&r);
    let db = ww + wh + wt + rw + rh + rt;
    println!(
        "{label:<26} wall {wall:>7.1}s ({:.2} ms/file) | writes {wn:>7} tx: wait {ww:.1}s hold {wh:.1}s commit {wt:.1}s | reads {rn:>7} tx: {:.1}s | database total {db:.1}s ({:.0}% of wall) | rest {:.1}s",
        wall * 1000.0 / files as f64,
        rw + rh + rt,
        db * 100.0 / wall,
        wall - db
    );
}

/// Profiles each part of the import on its own and then the whole, for one tree size.
fn profile(files: usize) {
    let src = build(files);
    let e = env_in(src);
    let ctx = || OpContext::new("prof", "prof");
    println!("== {files} files");

    // 1. The scan alone: no database, no hashing.
    let t = Instant::now();
    let (mut cursor, mut pages, mut seen) = (None, 0usize, 0usize);
    let mut page_times = Vec::new();
    loop {
        let pt = Instant::now();
        let page = block_on(e.provider.scan(
            ScanRequest {
                cursor: cursor.take(),
                limit: 500,
            },
            ctx(),
        ))
        .unwrap();
        page_times.push(pt.elapsed().as_secs_f64() * 1000.0);
        seen += page.entries.len();
        pages += 1;
        match page.next {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    let scan = t.elapsed().as_secs_f64();
    let tenth = (page_times.len() / 10).max(1);
    let avg = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    println!(
        "scan only                  {scan:>7.1}s ({:.3} ms/file), {pages} pages, {seen} entries; per page: first 10% avg {:.1} ms, last 10% avg {:.1} ms",
        scan * 1000.0 / files as f64,
        avg(&page_times[..tenth]),
        avg(&page_times[page_times.len() - tenth..])
    );

    // 2. Hashing alone: the provider's `verify` at hash level for every file.
    let t = Instant::now();
    let mut ok = 0usize;
    for d in 0..files.div_ceil(100) {
        for f in 0..100.min(files - d * 100) {
            let loc = Locator::UserFile(format!("d{d:04}/f{f:03}.dat")).encode();
            let r = block_on(e.provider.verify(loc, VerifyLevel::Hash, ctx())).unwrap();
            ok += usize::from(r.exists);
        }
    }
    let hash = t.elapsed().as_secs_f64();
    assert_eq!(ok, files);
    println!(
        "hash only (verify Hash)    {hash:>7.1}s ({:.3} ms/file)",
        hash * 1000.0 / files as f64
    );

    // 3. The whole import, with every database transaction timed.
    let timed = Timed::new(&e.store);
    let mut deps = e.deps();
    deps.store = &timed;
    deps.page_size = 500;
    for (label, mode, expect_new) in [
        ("import (first)", RescanMode::Fast, true),
        ("fast rescan", RescanMode::Fast, false),
        ("deep rescan", RescanMode::Deep, false),
    ] {
        let t = Instant::now();
        let r = e.try_import(&deps, mode).unwrap();
        let wall = t.elapsed().as_secs_f64();
        assert_eq!(r.imported, if expect_new { files } else { 0 });
        report(label, wall, &timed, files);
    }

    // 4. Incremental: 100 files change (new bytes, same size). A fast rescan finds them by the
    // modification time, an unchanged tree costs what the fast rescan above cost.
    std::thread::sleep(std::time::Duration::from_millis(50));
    for n in 0..100usize {
        let (d, f) = (n * 7 % files.div_ceil(100), n % 100);
        let path = e.path(&format!("d{d:04}/f{f:03}.dat"));
        if path.exists() {
            let mut b = std::fs::read(&path).unwrap();
            b[10] ^= 0xFF;
            std::fs::write(&path, b).unwrap();
        }
    }
    let t = Instant::now();
    let r = e.try_import(&deps, RescanMode::Fast).unwrap();
    println!(
        "incremental (100 changed)  fast rescan {:.1}s, local_modified={}",
        t.elapsed().as_secs_f64(),
        r.local_modified
    );

    // 5. Size on disk and the latency of the first page of a listing.
    let db = e.db_dir.path().join("catalog.db");
    let wal = e.db_dir.path().join("catalog.db-wal");
    let size = |p: &std::path::Path| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    println!(
        "catalog size: {:.1} MiB database + {:.1} MiB log = {:.0} bytes per file",
        size(&db) as f64 / 1048576.0,
        size(&wal) as f64 / 1048576.0,
        (size(&db) + size(&wal)) as f64 / files as f64
    );
    let folders = with_read(&e.store, |r| r.list_child_folders(e.target.folder)).unwrap();
    let first = folders[0].folder_id;
    let time = |label: &str, f: &dyn Fn()| {
        let t = Instant::now();
        for _ in 0..50 {
            f();
        }
        println!(
            "{label:<26} {:.3} ms per call",
            t.elapsed().as_secs_f64() * 1000.0 / 50.0
        );
    };
    time("list folders (root)", &|| {
        with_read(&e.store, |r| r.list_child_folders(e.target.folder)).unwrap();
    });
    time("first page of 100 entries", &|| {
        with_read(&e.store, |r| r.list_entries(first, None, 100)).unwrap();
    });
}

#[test]
#[ignore = "profiling for M3.8; run in release with --nocapture"]
fn profile_import_1k() {
    profile(1_000);
}

#[test]
#[ignore = "profiling for M3.8; run in release with --nocapture"]
fn profile_import_10k() {
    profile(10_000);
}

#[test]
#[ignore = "stress for M3.8; run in release with --nocapture, takes about 20 minutes"]
fn profile_import_500k() {
    profile(500_000);
}

#[test]
#[ignore = "profiling for M3.8; run in release with --nocapture"]
fn profile_import_20k() {
    profile(20_000);
}

#[test]
#[ignore = "profiling for M3.8; run in release with --nocapture"]
fn profile_import_80k() {
    profile(80_000);
}
