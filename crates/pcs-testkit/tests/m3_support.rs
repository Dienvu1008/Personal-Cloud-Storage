//! Tests for the M3.0 test support itself: if the harness lies, every later engine test lies.
use pcs_domain::delete::Confirmation;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::transfer::SuspendReason;
use pcs_domain::StorageObjectId;
use pcs_ports::*;
use pcs_testkit::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn ctx() -> OpContext {
    OpContext::new("t", "t")
}

fn put(p: &FakeProvider, dir: &TestDir, n: u8, bytes: &[u8]) -> PResult<PutOutcome> {
    let src = dir.write(&format!("s{n}"), bytes);
    block_on(p.put(
        PutRequest {
            object_id: StorageObjectId::from_bytes([n; 16]),
            source_path: src,
            expected_size: bytes.len() as u64,
            marker: format!("m{n}"),
            hints: None,
            resume: None,
        },
        ctx(),
    ))
}

fn stored(r: PResult<PutOutcome>) -> ProviderLocator {
    match r {
        Ok(PutOutcome::Stored { locator, .. }) => locator,
        other => panic!("{other:?}"),
    }
}

#[test]
fn manual_clock_moves_only_when_told_including_backwards() {
    let c = ManualClock::new(1_000);
    assert_eq!(
        (c.now_ms(), c.now_ms()),
        (1_000, 1_000),
        "reading never advances it"
    );
    c.advance(500);
    assert_eq!(c.now_ms(), 1_500);
    c.set(200); // a jump back, as after a manual clock change or a restore from sleep
    assert_eq!(c.now_ms(), 200);
}

#[test]
fn diagnostics_and_platform_fakes_record_and_script() {
    let d = MemoryDiagnostics::new();
    d.emit(DiagEvent::new(Level::Info, "a").with("n", DiagValue::Uint(1)));
    d.emit(DiagEvent::new(Level::Warn, "b"));
    assert_eq!(d.names(), vec!["a", "b"]);
    assert_eq!(d.events()[0].fields, vec![("n", DiagValue::Uint(1))]);

    let p = ScriptedExecution::new();
    assert_eq!(p.policy(), ExecutionPolicy::default());
    p.set_reasons(SuspendReason::NetworkLost.bit() | SuspendReason::AppBackgrounded.bit());
    assert_eq!(p.policy().suspend_reasons, 3);
    assert_eq!(AlwaysAllowed.policy().suspend_reasons, 0);
}

#[test]
fn run_bounded_keeps_order_and_never_exceeds_the_thread_bound() {
    let active = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let futs: Vec<_> = (0..24usize)
        .map(|i| {
            let (a, p) = (active.clone(), peak.clone());
            async move {
                let now = a.fetch_add(1, Ordering::SeqCst) + 1;
                p.fetch_max(now, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(5));
                a.fetch_sub(1, Ordering::SeqCst);
                i * 2
            }
        })
        .collect();
    let out = run_bounded(3, futs);
    assert_eq!(
        out,
        (0..24).map(|i| i * 2).collect::<Vec<_>>(),
        "results in input order"
    );
    let peak = peak.load(Ordering::SeqCst);
    assert!((1..=3).contains(&peak), "peak concurrency {peak}");
    assert!(run_bounded::<u8, std::future::Ready<u8>>(4, vec![]).is_empty());
}

#[test]
fn fake_local_files_hash_like_the_fake_provider() {
    let dir = TestDir::new("kit-files");
    let f = FakeLocalFiles;
    let data = b"some bytes".to_vec();
    let p = dir.write("a", &data);
    let digest = block_on(f.hash_file(p.clone(), ctx())).unwrap();
    let fake = FakeProvider::new();
    let loc = stored(put(&fake, &dir, 1, &data));
    let v = block_on(fake.verify(loc, VerifyLevel::Hash, ctx())).unwrap();
    assert_eq!(
        v.payload_hash,
        Some(digest.hash),
        "same digest for the same bytes"
    );
    assert_eq!(digest.size, data.len() as u64);
    assert_eq!(f.file_len(&p).unwrap(), data.len() as u64);

    // Publish never replaces, remove is idempotent.
    let to = dir.path().join("b");
    f.publish_no_replace(&p, &to).unwrap();
    assert!(!p.exists());
    let again = dir.write("c", b"x");
    assert!(matches!(
        f.publish_no_replace(&again, &to),
        Err(ProviderError::Collision(_))
    ));
    f.remove_file(&again).unwrap();
    f.remove_file(&again).unwrap();
    assert_eq!(f.file_len(&again), Err(ProviderError::NotFound));
}

#[test]
fn fake_provider_size_limit_is_configurable_and_enforced() {
    let dir = TestDir::new("kit-limit");
    let p = FakeProvider::new();
    assert_eq!(
        block_on(p.capabilities()).unwrap().max_object_size,
        Some(64 * 1024 * 1024)
    );
    p.set_max_object_size(Some(10));
    assert_eq!(
        block_on(p.capabilities()).unwrap().max_object_size,
        Some(10)
    );
    assert!(matches!(
        put(&p, &dir, 1, &[0u8; 11]),
        Err(ProviderError::TooLarge {
            size: 11,
            limit: 10
        })
    ));
    assert_eq!(p.object_count(), 0);
    stored(put(&p, &dir, 2, &[0u8; 10]));
    p.set_max_object_size(None);
    assert_eq!(block_on(p.capabilities()).unwrap().max_object_size, None);
    stored(put(&p, &dir, 3, &[0u8; 100]));
}

#[test]
fn fake_provider_scripted_verify_trash_restore_and_purge_faults() {
    let dir = TestDir::new("kit-faults");
    let p = FakeProvider::new();
    let loc = stored(put(&p, &dir, 1, b"payload"));

    p.push_fault(FakeFault::FailNextVerify(ProviderError::AuthRequired));
    assert_eq!(
        block_on(p.verify(loc.clone(), VerifyLevel::Size, ctx())),
        Err(ProviderError::AuthRequired)
    );
    let ok = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx())).unwrap();
    p.push_fault(FakeFault::NextVerifyWrongHash);
    let wrong = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx())).unwrap();
    assert_ne!(wrong.payload_hash, ok.payload_hash, "a lying verify");
    assert_eq!(
        block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx())).unwrap(),
        ok,
        "one-shot"
    );

    p.push_fault(FakeFault::FailNextTrash(ProviderError::Unavailable(
        "down".into(),
    )));
    assert!(matches!(
        block_on(p.trash(loc.clone(), ctx())),
        Err(ProviderError::Unavailable(_))
    ));
    let t = block_on(p.trash(loc.clone(), ctx())).unwrap().trash;
    p.push_fault(FakeFault::FailNextRestore(ProviderError::Permanent(
        "no".into(),
    )));
    let req = || RestoreRequest {
        trash: t.clone(),
        alternative: None,
    };
    assert!(matches!(
        block_on(p.restore(req(), ctx())),
        Err(ProviderError::Permanent(_))
    ));
    p.push_fault(FakeFault::FailNextPurge(ProviderError::Io("disk".into())));
    let purge = || PurgeConfirmation {
        trash: t.clone(),
        confirmed: Confirmation::Confirmed,
    };
    assert!(matches!(
        block_on(p.purge(purge(), ctx())),
        Err(ProviderError::Io(_))
    ));
    // The item survived every failed call.
    assert_eq!(block_on(p.restore(req(), ctx())).unwrap().locator, loc);
}

#[test]
fn fake_provider_can_lose_or_damage_an_object() {
    let dir = TestDir::new("kit-damage");
    let p = FakeProvider::new();
    let data = b"abcdef";
    let loc = stored(put(&p, &dir, 1, data));
    let good = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx()))
        .unwrap()
        .payload_hash;
    assert!(p.corrupt_object(&loc));
    let bad = block_on(p.verify(loc.clone(), VerifyLevel::Hash, ctx())).unwrap();
    assert!(bad.exists);
    assert_ne!(
        bad.payload_hash, good,
        "damage is visible to a hash verification"
    );
    assert_eq!(
        bad.size,
        Some(data.len() as u64),
        "and invisible to a size check"
    );
    assert!(p.forget_object(&loc));
    assert!(
        !block_on(p.verify(loc.clone(), VerifyLevel::Size, ctx()))
            .unwrap()
            .exists
    );
    assert!(!p.forget_object(&loc) && !p.corrupt_object(&loc));
}
