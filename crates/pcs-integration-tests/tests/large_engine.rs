//! HD-1 (M3.6): a 4 GiB file through the transfer engine on real Local Disk roots: upload with
//! read-back verification, a verify job, download, and replication to a second root. Ignored by
//! default. Run it in release, alone, with the peak working set measured from outside the process
//! (see the M3.6 evidence). The file system needs about 16 GiB free at the peak.
mod common;

use common::eng::*;
use pcs_application::transfer::*;
use pcs_domain::enums::*;
use pcs_testkit::block_on;
use std::io::Write;

const SIZE: u64 = 4 * 1024 * 1024 * 1024;
const BUF: usize = 1024 * 1024;
/// SHA-256 of the generated file, computed by `sha2` directly in the Local Disk large-file test
/// (`crates/pcs-infra-localdisk/tests/large.rs`, same generator). Independent of the engine.
const EXPECTED_SHA256: &str = "e9562d192113ad5f2e96986edc6b1248f9bed5a1a739d1c6df37747ac0c49add";

fn generate(path: &std::path::Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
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

fn lap(label: &str, t: &mut std::time::Instant) {
    println!("{label}: {:.1} s", t.elapsed().as_secs_f64());
    *t = std::time::Instant::now();
}

#[test]
#[ignore = "writes about 16 GiB at its peak; run explicitly in release (M3.6, HD-1)"]
fn hd1_4gib_upload_verify_download_and_replicate_through_the_engine() {
    let w = disk_world();
    let src = w.work.path().join("src/big.bin");
    let mut t = std::time::Instant::now();
    generate(&src);
    lap("generate", &mut t);

    // Hash the source, queue the upload, run it (put + read-back hash verification).
    let asset =
        block_on(
            w.engine
                .prepare_upload(&w.env(), w.cat.owner, src.clone(), "big.bin", ctx()),
        )
        .unwrap();
    lap("prepare (hash)", &mut t);
    let a = w
        .cat
        .snapshot()
        .assets
        .into_iter()
        .find(|a| a.asset_id == asset)
        .unwrap();
    assert_eq!(a.size_bytes, SIZE);
    assert_eq!(
        a.plaintext_hash.map(|h| h.to_hex()).as_deref(),
        Some(EXPECTED_SHA256)
    );
    let up = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(w.drive(1), vec![(up, RunOutcome::Completed)]);
    lap("upload + read-back verify", &mut t);
    let obj = w.objects()[0].clone();
    assert_eq!(
        (obj.state, obj.verification),
        (ObjectState::Present, Verification::VerifiedHash)
    );
    assert_eq!(obj.size_bytes, SIZE);

    // A verify job.
    let vf = w
        .engine
        .enqueue_verify(&w.env(), obj.storage_object_id, 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(w.drive(1), vec![(vf, RunOutcome::Completed)]);
    lap("verify job", &mut t);

    // Download, compare with an independent hash, then remove the copy to keep disk use bounded.
    let out = w.work.path().join("out");
    std::fs::create_dir_all(&out).unwrap();
    let target = out.join("big.bin");
    let dl = w
        .engine
        .enqueue_download(&w.env(), obj.storage_object_id, target.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(w.drive(1), vec![(dl, RunOutcome::Completed)]);
    lap("download", &mut t);
    let d = block_on(w.files.hash_file(target.clone(), ctx())).unwrap();
    assert_eq!((d.size, d.hash.to_hex().as_str()), (SIZE, EXPECTED_SHA256));
    lap("hash of the downloaded file", &mut t);
    std::fs::remove_file(&target).unwrap();

    // Replication to a second root: fetch into a temporary file, upload, verify, remove the file.
    let second = add_disk(&w);
    let tmp = w.work.path().join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let rep = w
        .engine
        .enqueue_replication(&w.env(), obj.storage_object_id, second, tmp.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(w.drive(1), vec![(rep, RunOutcome::Completed)]);
    lap("replicate", &mut t);
    let copy = w
        .objects()
        .into_iter()
        .find(|o| o.provider_id == second)
        .unwrap();
    assert_eq!(
        (copy.state, copy.verification),
        (ObjectState::Present, Verification::VerifiedHash)
    );
    assert_eq!(copy.payload_hash, obj.payload_hash);
    assert_eq!(
        std::fs::read_dir(&tmp).unwrap().count(),
        0,
        "the temporary file is gone"
    );
}
