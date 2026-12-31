//! H-4 (M3.7): the worker pool under failure. Deterministic: thread start failures are injected
//! through the pool's spawner, jobs are held with a gate, and futures are polled by hand.
mod common;
use pcs_infra_localdisk::pool::Pool;
use pcs_ports::*;
use pcs_testkit::{block_on, poll_once, CountingWaker, Gate};
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn token() -> CancelToken {
    CancelToken::new()
}

#[test]
fn h4_a_pool_whose_threads_could_not_start_refuses_work_instead_of_hanging() {
    let pool = Pool::with_spawner(4, 8, &|_, _| Err(std::io::Error::other("no threads")));
    assert_eq!(pool.worker_count(), 0);
    // The job is refused on the first poll: `Ready(Err(Unavailable))`, never `Pending`.
    let mut fut = pin!(pool.run(token(), || Ok(1u32)));
    let waker = CountingWaker::new();
    match poll_once(&mut fut, &waker) {
        std::task::Poll::Ready(Err(ProviderError::Unavailable(_))) => {}
        other => panic!("expected an immediate Unavailable, got {other:?}"),
    }
}

#[test]
fn h4b_a_pool_that_started_only_some_threads_runs_with_those_and_stays_bounded() {
    let started = Arc::new(AtomicUsize::new(0));
    let s = started.clone();
    let pool = Pool::with_spawner(4, 16, &move |i, body| {
        // Only the first thread starts.
        if i == 0 {
            s.fetch_add(1, Ordering::SeqCst);
            std::thread::Builder::new().spawn(body)
        } else {
            Err(std::io::Error::other("no more threads"))
        }
    });
    assert_eq!(
        (pool.worker_count(), started.load(Ordering::SeqCst)),
        (1, 1)
    );
    let futs: Vec<_> = (0..12u32)
        .map(|n| {
            pool.run(token(), move || {
                std::thread::sleep(std::time::Duration::from_millis(2));
                Ok(n)
            })
        })
        .collect();
    let out: Vec<u32> = pcs_testkit::run_bounded(4, futs)
        .into_iter()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(out, (0..12).collect::<Vec<_>>());
    assert_eq!(
        pool.max_active(),
        1,
        "one worker never runs two jobs at once"
    );
}

#[test]
fn h4c_a_job_that_panics_does_not_kill_the_worker_or_the_pool() {
    let pool = Pool::new(1, 4);
    let r = block_on(pool.run(token(), || -> PResult<u32> {
        // A bug inside a job.
        let v: Vec<u32> = Vec::new();
        Ok(v[3])
    }));
    assert!(
        matches!(r, Err(ProviderError::Unavailable(_))),
        "the caller learns that the job did not finish: {r:?}"
    );
    // The same single worker still serves later jobs, and the pool is idle again.
    assert_eq!(block_on(pool.run(token(), || Ok(7u32))).unwrap(), 7);
    pool.wait_idle();
}

#[test]
fn h4d_a_future_waiting_for_space_registers_once_and_unregisters_when_dropped() {
    let pool = Pool::new(1, 1);
    let gate = Gate::new();
    // Occupy the worker, then fill the queue.
    let g = gate.clone();
    let mut running = Box::pin(pool.run(token(), move || {
        block_on(g.wait());
        Ok(1u32)
    }));
    let waker = CountingWaker::new();
    assert!(poll_once(&mut running, &waker).is_pending());
    // Wait until the worker took the job, then queue one more job (fills the queue of 1).
    while pool.max_active() == 0 {
        std::thread::yield_now();
    }
    let mut queued = Box::pin(pool.run(token(), || Ok(2u32)));
    assert!(poll_once(&mut queued, &waker).is_pending());
    // Now a third job has to wait for space. Polling it many times must not grow the list.
    let mut waiting = Box::pin(pool.run(token(), || Ok(3u32)));
    for _ in 0..1000 {
        assert!(poll_once(&mut waiting, &waker).is_pending());
    }
    assert_eq!(
        pool.waiting_futures(),
        1,
        "one registration however often it is polled"
    );
    // Dropping the waiting future removes its registration.
    drop(waiting);
    assert_eq!(pool.waiting_futures(), 0);
    // Many futures created and dropped while waiting leave nothing behind.
    for _ in 0..200 {
        let mut w = Box::pin(pool.run(token(), || Ok(4u32)));
        assert!(poll_once(&mut w, &CountingWaker::new()).is_pending());
    }
    assert_eq!(pool.waiting_futures(), 0);
    gate.open();
    assert_eq!(block_on(running).unwrap(), 1);
    assert_eq!(block_on(queued).unwrap(), 2);
}

#[test]
fn h4e_dropping_the_pool_wakes_waiting_futures_and_refuses_queued_work() {
    let pool = Pool::new(1, 1);
    let gate = Gate::new();
    let g = gate.clone();
    let mut running = Box::pin(pool.run(token(), move || {
        block_on(g.wait());
        Ok(1u32)
    }));
    let waker = CountingWaker::new();
    assert!(poll_once(&mut running, &waker).is_pending());
    while pool.max_active() == 0 {
        std::thread::yield_now();
    }
    let mut queued = Box::pin(pool.run(token(), || Ok(2u32)));
    assert!(poll_once(&mut queued, &waker).is_pending());
    let mut waiting = Box::pin(pool.run(token(), || Ok(3u32)));
    let wake_waiting = CountingWaker::new();
    assert!(poll_once(&mut waiting, &wake_waiting).is_pending());
    drop(pool);
    assert!(
        wake_waiting.count() >= 1,
        "the waiting future was woken by the shutdown"
    );
    assert!(matches!(
        block_on(waiting),
        Err(ProviderError::Unavailable(_))
    ));
    assert!(matches!(
        block_on(queued),
        Err(ProviderError::Unavailable(_))
    ));
    gate.open();
    // The job that was already running finishes normally.
    assert_eq!(block_on(running).unwrap(), 1);
}
