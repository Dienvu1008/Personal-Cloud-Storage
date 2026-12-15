//! Local Disk async behavior: AT-4 (cancellation, CN-1..CN-5) and AT-5 (bounded pool, CC-2..CC-4).
mod common;

use common::*;
use pcs_infra_localdisk::LocalDiskConfig;
use pcs_ports::*;
use pcs_testkit::{block_on, poll_once, CountingWaker, TestDir};
use std::sync::Arc;
use std::task::Poll;
use std::time::Instant;

fn assert_nothing_visible(p: &pcs_infra_localdisk::LocalDiskProvider, marker: &str) {
    assert_eq!(
        tmp_leftovers(p.root()),
        Vec::<String>::new(),
        "temp cleaned"
    );
    assert_eq!(object_files(p.root()), Vec::<String>::new(), "no object");
    assert!(block_on(p.find_by_marker(marker.into(), ctx("f")))
        .unwrap()
        .is_empty());
}

#[test]
fn at4_cancel_before_start() {
    let dir = TestDir::new("ld-at4a");
    let p = open_managed(&dir);
    let c = ctx("c");
    c.cancel.cancel();
    let r = block_on(p.put(put_req(&dir, 1, b"data", "m"), c));
    assert_eq!(r, Err(ProviderError::Cancelled));
    assert_nothing_visible(&p, "m");
}

#[test]
fn at4_cancel_mid_transfer() {
    let dir = TestDir::new("ld-at4b");
    let hooks = TestHooks::new();
    hooks.pause_before_chunk(2);
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let c = ctx("c");
    let token = c.cancel.clone();
    let mut fut = p.put(put_req(&dir, 1, &pattern(3 * 1024 * 1024, 1), "m"), c);
    let w = CountingWaker::new();
    assert!(poll_once(&mut fut, &w).is_pending());
    hooks.wait_reached();
    assert!(
        !tmp_leftovers(p.root()).is_empty(),
        "the transfer is in progress"
    );
    token.cancel();
    hooks.release();
    assert_eq!(block_on(fut), Err(ProviderError::Cancelled));
    assert_eq!(hooks.chunks(), 2, "stopped at the next chunk boundary");
    assert_nothing_visible(&p, "m");
}

#[test]
fn at4_dropping_the_future_cancels_the_work() {
    let dir = TestDir::new("ld-at4c");
    let hooks = TestHooks::new();
    hooks.pause_before_chunk(2);
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let mut fut = p.put(
        put_req(&dir, 1, &pattern(3 * 1024 * 1024, 1), "m"),
        ctx("c"),
    );
    let w = CountingWaker::new();
    assert!(poll_once(&mut fut, &w).is_pending());
    hooks.wait_reached();
    drop(fut);
    hooks.release();
    p.pool().wait_idle();
    assert_eq!(hooks.chunks(), 2, "work stopped after the drop");
    assert_nothing_visible(&p, "m");
}

#[test]
fn at4_cancel_after_the_commit_point_returns_stored() {
    let dir = TestDir::new("ld-at4d");
    let p = open_managed(&dir);
    let c = ctx("c");
    let token = c.cancel.clone();
    let c = c.with_failpoints(Arc::new(CancelAt {
        point: "ld.put.after_commit",
        token: token.clone(),
    }));
    let data = pattern(70_000, 4);
    let r = block_on(p.put(put_req(&dir, 1, &data, "m"), c));
    assert!(token.is_cancelled());
    let Ok(PutOutcome::Stored { locator, .. }) = r else {
        panic!("CN-4: expected Stored, got {r:?}")
    };
    let temp = dir.path().join("back.tmp");
    get_to(&p, &locator, &temp).unwrap();
    assert_eq!(std::fs::read(&temp).unwrap(), data);
}

#[test]
fn at4_cancel_just_before_the_commit_point_leaves_nothing() {
    let dir = TestDir::new("ld-at4e");
    let p = open_managed(&dir);
    let c = ctx("c");
    let token = c.cancel.clone();
    let c = c.with_failpoints(Arc::new(CancelAt {
        point: "ld.put.after_sidecar",
        token,
    }));
    let r = block_on(p.put(put_req(&dir, 1, b"almost", "m"), c));
    assert_eq!(r, Err(ProviderError::Cancelled));
    assert_nothing_visible(&p, "m");
}

#[test]
fn at4_cancelled_get_leaves_no_partial_file() {
    let dir = TestDir::new("ld-at4f");
    let hooks = TestHooks::new();
    let (p, _) = open_with(
        &managed_root(&dir),
        LocalDiskConfig::default(),
        hooks.clone(),
    );
    let (loc, _, _) = put_ok(&p, put_req(&dir, 1, &pattern(3 * 1024 * 1024, 1), "m"));
    // The put used chunks 1..=4 (three full chunks and the final empty read). Pause the get's 2nd.
    hooks.pause_before_chunk(hooks.chunks() + 2);
    let c = ctx("g");
    let token = c.cancel.clone();
    let temp = dir.path().join("dl.part");
    let mut fut = p.get(
        GetRequest {
            locator: loc,
            temp_path: temp.clone(),
            resume: None,
        },
        c,
    );
    let w = CountingWaker::new();
    assert!(poll_once(&mut fut, &w).is_pending());
    hooks.wait_reached();
    token.cancel();
    hooks.release();
    assert_eq!(block_on(fut), Err(ProviderError::Cancelled));
    assert!(
        !temp.exists(),
        "CN-5: never left where it could look complete"
    );
}

#[test]
fn at5_queue_full_pends_then_progresses() {
    let dir = TestDir::new("ld-at5");
    let hooks = TestHooks::new();
    hooks.pause_before_chunk(1);
    let cfg = LocalDiskConfig {
        workers: 1,
        queue_capacity: 1,
        chunk: 4096,
    };
    let (p, _) = open_with(&managed_root(&dir), cfg, hooks.clone());
    let mut a = p.put(put_req(&dir, 1, b"a", "m"), ctx("a"));
    let mut b = p.put(put_req(&dir, 2, b"b", "m"), ctx("b"));
    let mut c = p.put(put_req(&dir, 3, b"c", "m"), ctx("c"));
    let (wa, wb, wc) = (
        CountingWaker::new(),
        CountingWaker::new(),
        CountingWaker::new(),
    );
    assert!(poll_once(&mut a, &wa).is_pending());
    hooks.wait_reached(); // the only worker is busy with A
    assert!(poll_once(&mut b, &wb).is_pending(), "B is queued");
    assert!(
        poll_once(&mut c, &wc).is_pending(),
        "C waits for queue space"
    );
    assert_eq!(wc.count(), 0, "no spurious wake while the queue is full");
    hooks.release();
    let start = Instant::now();
    while wc.count() == 0 {
        assert!(start.elapsed() < WAIT, "C was never woken");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    for (name, f) in [("a", a), ("b", b), ("c", c)] {
        assert!(
            matches!(block_on(f), Ok(PutOutcome::Stored { .. })),
            "{name} completes"
        );
    }
    assert_eq!(p.pool().max_active(), 1, "never more than one worker");
    assert!(wa.count() >= 1, "A was woken when its work completed");
    assert_eq!(list_all(&p, 10).len(), 3);
}

#[test]
fn cc4_dropping_the_pool_completes_queued_futures_with_unavailable() {
    // Provider futures borrow the provider, so CC-4 is exercised on the pool the provider owns.
    use pcs_infra_localdisk::pool::Pool;
    use std::sync::mpsc;
    let pool = Pool::new(1, 4);
    let (started_tx, started_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let mut running = pool.run(CancelToken::new(), move || {
        let _ = started_tx.send(());
        let _ = release_rx.recv_timeout(WAIT);
        Ok(1u32)
    });
    let mut queued = pool.run(CancelToken::new(), || Ok(2u32));
    let (w1, w2) = (CountingWaker::new(), CountingWaker::new());
    assert!(poll_once(&mut running, &w1).is_pending());
    started_rx.recv_timeout(WAIT).unwrap();
    assert!(
        poll_once(&mut queued, &w2).is_pending(),
        "queued behind the busy worker"
    );
    drop(pool);
    assert!(w2.count() >= 1, "the queued future is woken on shutdown");
    assert!(matches!(
        poll_once(&mut queued, &w2),
        Poll::Ready(Err(ProviderError::Unavailable(_)))
    ));
    // The running job finishes normally; its result is still delivered.
    release_tx.send(()).unwrap();
    assert_eq!(block_on(running), Ok(1));
    // A future created before shutdown but never submitted reports Unavailable too.
    let pool = Pool::new(1, 1);
    let mut late = pool.run(CancelToken::new(), || Ok(3u32));
    drop(pool);
    assert!(matches!(
        poll_once(&mut late, &CountingWaker::new()),
        Poll::Ready(Err(ProviderError::Unavailable(_)))
    ));
}
