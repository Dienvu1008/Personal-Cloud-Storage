//! M2.2: async contract against the FakeProvider (AT-1, AT-2, AT-3, AT-6, AT-7).
use pcs_domain::StorageObjectId;
use pcs_ports::*;
use pcs_testkit::*;
use std::sync::Arc;
use std::task::Poll;

fn put_req(dir: &TestDir, n: u8, bytes: &[u8]) -> PutRequest {
    let src = dir.write(&format!("s{n}"), bytes);
    PutRequest {
        object_id: StorageObjectId::from_bytes([n; 16]),
        source_path: src,
        expected_size: bytes.len() as u64,
        marker: format!("m{n}"),
        hints: None,
        resume: None,
    }
}

#[test]
fn at2_fake_provider_passes_the_contract_suite() {
    let p = FakeProvider::new();
    pcs_testkit::contract::run(&p, pcs_testkit::contract::Seed::ViaPut);
}

#[test]
fn at1_block_on_drives_a_future_that_completes_on_another_thread() {
    let gate = Gate::new();
    let g2 = gate.clone();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(30));
        g2.open();
    });
    block_on(gate.wait());
    t.join().unwrap();
    assert!(gate.is_open());
}

#[test]
fn at6_pending_future_is_woken_exactly_when_its_work_completes() {
    let dir = TestDir::new("at6");
    let p = FakeProvider::new();
    let gate = Gate::new();
    p.set_put_gate(gate.clone());
    let waker = CountingWaker::new();
    let mut fut = p.put(put_req(&dir, 1, b"abc"), OpContext::new("op", "k"));
    assert!(matches!(poll_once(&mut fut, &waker), Poll::Pending));
    assert!(
        matches!(poll_once(&mut fut, &waker), Poll::Pending),
        "no spurious completion"
    );
    assert_eq!(waker.count(), 0, "not woken before the work completes");
    gate.open();
    assert!(waker.count() >= 1, "woken when the gate opens");
    match poll_once(&mut fut, &waker) {
        Poll::Ready(Ok(PutOutcome::Stored { stored_size, .. })) => assert_eq!(stored_size, 3),
        other => panic!("{other:?}"),
    }
}

#[test]
fn at3_scripted_faults_drive_unknown_outcomes_and_errors() {
    let dir = TestDir::new("at3");
    let p = FakeProvider::new();
    p.push_fault(FakeFault::NextPutUnknownNotStored);
    assert_eq!(
        block_on(p.put(put_req(&dir, 1, b"a"), OpContext::new("1", "1"))).unwrap(),
        PutOutcome::Unknown
    );
    assert!(
        block_on(p.find_by_marker("m1".into(), OpContext::new("f", "f")))
            .unwrap()
            .is_empty(),
        "not stored"
    );
    p.push_fault(FakeFault::NextPutUnknownButStored);
    assert_eq!(
        block_on(p.put(put_req(&dir, 2, b"b"), OpContext::new("2", "2"))).unwrap(),
        PutOutcome::Unknown
    );
    assert_eq!(
        block_on(p.find_by_marker("m2".into(), OpContext::new("f", "f")))
            .unwrap()
            .len(),
        1,
        "stored although the outcome was unknown: reconcile, never retry blindly"
    );
    p.push_fault(FakeFault::FailNextPut(ProviderError::RateLimited {
        wait_ms: 50,
    }));
    assert_eq!(
        block_on(p.put(put_req(&dir, 3, b"c"), OpContext::new("3", "3"))),
        Err(ProviderError::RateLimited { wait_ms: 50 })
    );
    p.push_fault(FakeFault::FailNextGet(ProviderError::Io("disk".into())));
    let loc = match block_on(p.put(put_req(&dir, 4, b"d"), OpContext::new("4", "4"))).unwrap() {
        PutOutcome::Stored { locator, .. } => locator,
        o => panic!("{o:?}"),
    };
    let r = block_on(p.get(
        GetRequest {
            locator: loc,
            temp_path: dir.path().join("g"),
            resume: None,
        },
        OpContext::new("g", "g"),
    ));
    assert_eq!(r, Err(ProviderError::Io("disk".into())));
}

#[test]
fn at4_cancellation_while_waiting_leaves_nothing_stored() {
    let dir = TestDir::new("at4");
    let p = FakeProvider::new();
    let gate = Gate::new();
    p.set_put_gate(gate.clone());
    let ctx = OpContext::new("c", "c");
    let cancel = ctx.cancel.clone();
    let waker = CountingWaker::new();
    let mut fut = p.put(put_req(&dir, 1, b"abc"), ctx);
    assert!(matches!(poll_once(&mut fut, &waker), Poll::Pending));
    cancel.cancel();
    gate.open();
    assert!(matches!(
        poll_once(&mut fut, &waker),
        Poll::Ready(Err(ProviderError::Cancelled))
    ));
    assert_eq!(p.object_count(), 0, "a cancelled put leaves no object");
}

#[test]
fn at7_object_safety_and_send() {
    fn assert_send<T: Send>(_: &T) {}
    let p: Arc<dyn StorageProvider> = Arc::new(FakeProvider::new());
    let f = p.capabilities();
    assert_send(&f);
    let caps = block_on(f).unwrap();
    assert!(caps.trash && caps.put);
}

#[test]
fn cancel_on_drop_cancels_only_when_armed() {
    let t = CancelToken::new();
    drop(CancelOnDrop::new(t.clone()));
    assert!(t.is_cancelled());
    let t2 = CancelToken::new();
    let mut g = CancelOnDrop::new(t2.clone());
    g.disarm();
    drop(g);
    assert!(!t2.is_cancelled());
}
