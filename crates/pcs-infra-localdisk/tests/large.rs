//! M2-A4 / O-4: a 4 GiB file is put, verified and got with bounded memory. Ignored by default
//! (it writes about 12 GiB). Run in release, one test per process, and measure the peak working set
//! from outside the process. See docs/evidence/step6/m2.6-large-file-and-m2-report.md.
mod common;

use common::*;
use pcs_infra_localdisk::locator::Locator;
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, NoHooks, RootKind};
use pcs_ports::*;
use pcs_testkit::{block_on, TestDir};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Instant;

const SIZE: u64 = 4 * 1024 * 1024 * 1024;
const BUF: usize = 1024 * 1024;

/// Writes `SIZE` bytes of a deterministic, non-repeating-per-MiB pattern and returns its SHA-256,
/// computed here with `sha2` directly (independent of the provider's streaming code).
fn generate(path: &std::path::Path) -> Sha256Digest {
    let mut f = std::io::BufWriter::with_capacity(BUF, std::fs::File::create(path).unwrap());
    let mut h = Sha256::new();
    let mut buf = vec![0u8; BUF];
    for block in 0..(SIZE / BUF as u64) {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = (i as u64 ^ block.wrapping_mul(0x9E37_79B9)) as u8;
        }
        buf[..8].copy_from_slice(&block.to_le_bytes());
        h.update(&buf);
        f.write_all(&buf).unwrap();
    }
    f.flush().unwrap();
    f.get_ref().sync_all().unwrap();
    Sha256Digest(h.finalize().into())
}

fn hash_file(path: &std::path::Path) -> (u64, Sha256Digest) {
    let mut f = std::fs::File::open(path).unwrap();
    let mut h = Sha256::new();
    let mut buf = vec![0u8; BUF];
    let mut n = 0u64;
    loop {
        let r = f.read(&mut buf).unwrap();
        if r == 0 {
            break;
        }
        h.update(&buf[..r]);
        n += r as u64;
    }
    (n, Sha256Digest(h.finalize().into()))
}

fn phase(name: &str, t: Instant) {
    let s = t.elapsed().as_secs_f64();
    println!(
        "phase {name}: {s:.1} s, {:.0} MiB/s",
        SIZE as f64 / 1048576.0 / s
    );
}

#[test]
#[ignore = "writes about 12 GiB; run explicitly in release (M2.6)"]
fn large_4gib_put_verify_get_with_bounded_memory() {
    let dir = TestDir::new("ld-4gib");
    let src_dir = dir.path().join("src");
    std::fs::create_dir(&src_dir).unwrap();
    let src = src_dir.join("big.bin");
    let t = Instant::now();
    let expected = generate(&src);
    phase("generate", t);

    let (p, _) = open_with(
        &dir.path().join("managed"),
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    );
    let t = Instant::now();
    let r = block_on(p.put(
        PutRequest {
            object_id: oid(1),
            source_path: src.clone(),
            expected_size: SIZE,
            marker: "big".into(),
            hints: None,
            resume: None,
        },
        ctx("put"),
    ))
    .unwrap();
    phase("put", t);
    let PutOutcome::Stored {
        locator,
        stored_size,
        payload_hash,
    } = r
    else {
        panic!("{r:?}")
    };
    assert_eq!((stored_size, payload_hash), (SIZE, expected), "put hash");

    let t = Instant::now();
    let v = block_on(p.verify(locator.clone(), VerifyLevel::Hash, ctx("verify"))).unwrap();
    phase("verify", t);
    assert_eq!(
        (v.size, v.payload_hash),
        (Some(SIZE), Some(expected)),
        "verify hash"
    );

    let out = dir.path().join("out.part");
    let t = Instant::now();
    let g = get_to(&p, &locator, &out).unwrap();
    phase("get", t);
    assert_eq!((g.size, g.payload_hash), (SIZE, expected), "get hash");
    let t = Instant::now();
    assert_eq!(
        hash_file(&out),
        (SIZE, expected),
        "independent hash of the downloaded copy"
    );
    phase("independent-rehash", t);
    std::fs::remove_file(&out).unwrap();
    drop(p);

    // The import hashing path: verify(Hash) of the file in place through a user-directory root.
    let (u, _) = LocalDiskProvider::open(
        &src_dir,
        RootKind::UserDirectory,
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    )
    .unwrap();
    let t = Instant::now();
    let v = block_on(u.verify(
        Locator::UserFile("big.bin".into()).encode(),
        VerifyLevel::Hash,
        ctx("uv"),
    ))
    .unwrap();
    phase("user-directory-verify", t);
    assert_eq!(v.payload_hash, Some(expected));
    println!("sha256 {}", expected.to_hex());
}
