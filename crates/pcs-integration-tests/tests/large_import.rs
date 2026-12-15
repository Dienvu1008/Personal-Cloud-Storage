//! M2-A4 for the import path (D-4: "the 4 GiB bounded-memory requirement remains applicable").
//! Ignored by default. Run in release, alone, with the peak working set measured from outside.
mod common;

use common::*;
use pcs_application::import::RescanMode;
use std::io::Write;

const SIZE: u64 = 4 * 1024 * 1024 * 1024;
const BUF: usize = 1024 * 1024;
/// SHA-256 of the generated file, computed with `sha2` directly by the Local Disk large-file test
/// (`crates/pcs-infra-localdisk/tests/large.rs`, same generator). Independent of the import path.
const EXPECTED_SHA256: &str = "e9562d192113ad5f2e96986edc6b1248f9bed5a1a739d1c6df37747ac0c49add";

/// The same deterministic pattern as the Local Disk large-file test.
fn generate(path: &std::path::Path) {
    let mut f = std::io::BufWriter::with_capacity(BUF, std::fs::File::create(path).unwrap());
    let mut buf = vec![0u8; BUF];
    for block in 0..(SIZE / BUF as u64) {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u64 ^ block.wrapping_mul(0x9E37_79B9)) as u8;
        }
        buf[..8].copy_from_slice(&block.to_le_bytes());
        f.write_all(&buf).unwrap();
    }
    f.flush().unwrap();
    f.get_ref().sync_all().unwrap();
}

#[test]
#[ignore = "writes 4 GiB; run explicitly in release (M2.6)"]
fn large_4gib_import_and_deep_rescan_with_bounded_memory() {
    let src = pcs_testkit::TestDir::new("pcs-it-4gib");
    generate(&src.path().join("big.bin"));
    let e = env_in(src);
    let t = std::time::Instant::now();
    let r = e.import(RescanMode::Fast);
    println!("import: {:.1} s", t.elapsed().as_secs_f64());
    assert_eq!(r.imported, 1, "{r:#?}");
    let s = e.snapshot();
    assert_eq!(s.assets[0].size_bytes, SIZE);
    assert_eq!(
        s.assets[0].plaintext_hash.map(|h| h.to_hex()).as_deref(),
        Some(EXPECTED_SHA256)
    );
    let t = std::time::Instant::now();
    let r = e.import(RescanMode::Deep);
    println!("deep rescan: {:.1} s", t.elapsed().as_secs_f64());
    assert_eq!(r.content_verified, 1, "{r:#?}");
}
