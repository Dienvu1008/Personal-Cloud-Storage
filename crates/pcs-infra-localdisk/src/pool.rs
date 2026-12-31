//! Bounded worker pool for blocking file-system work (provider-contract.md section 7). Std only.
//!
//! - A fixed number of worker threads (CC-2).
//! - A bounded queue. A submitting future stays `Pending` while the queue is full and is woken when
//!   space frees (CC-3). Nothing is dropped, nothing grows without bound.
//! - Dropping the pool stops the workers. Queued jobs are discarded and their futures complete with
//!   `Unavailable` (CC-4).
//! - Dropping a result future cancels its operation's token (CN-2), through `CancelOnDrop`.
//! - A pool whose workers could not be started refuses every job at once (`Unavailable`) instead of
//!   accepting work that nothing will ever run (M3.7, H-4). A worker survives a job that panics.
//! - A waiting future registers its waker at most once, and removes it when it is dropped, so the
//!   list of waiters is bounded by the number of futures that are actually waiting.
use pcs_ports::{CancelOnDrop, CancelToken, PResult, ProviderError};
use std::collections::VecDeque;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker};
use std::thread::JoinHandle;

type Job = Box<dyn FnOnce() + Send + 'static>;

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    /// One entry per waiting future: its id and its latest waker.
    space_waiters: Vec<(u64, Waker)>,
    shutdown: bool,
}

struct Inner {
    queue: Mutex<Queue>,
    work_cv: Condvar,
    idle_cv: Condvar,
    capacity: usize,
    active: AtomicUsize,
    max_active: AtomicUsize,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Pool {
    inner: Arc<Inner>,
    /// Workers that were actually started (not the number requested).
    workers: usize,
    handles: Vec<JoinHandle<()>>,
}

/// How a worker thread is started. Production uses `std::thread::Builder`. Tests inject failures.
pub type Spawner =
    dyn Fn(usize, Box<dyn FnOnce() + Send + 'static>) -> std::io::Result<JoinHandle<()>>;

impl std::fmt::Debug for Pool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("workers", &self.workers)
            .field("capacity", &self.inner.capacity)
            .finish()
    }
}

impl Pool {
    pub fn new(workers: usize, capacity: usize) -> Self {
        Self::with_spawner(workers, capacity, &|i, body| {
            std::thread::Builder::new()
                .name(format!("pcs-localdisk-{i}"))
                .spawn(body)
        })
    }

    /// Starts `workers` threads through `spawn`. Threads that cannot be started are not counted:
    /// the pool runs with the ones that started, and with none it is shut down from the start, so
    /// that every job fails with `Unavailable` instead of waiting forever.
    pub fn with_spawner(workers: usize, capacity: usize, spawn: &Spawner) -> Self {
        let workers = workers.max(1);
        let inner = Arc::new(Inner {
            queue: Mutex::new(Queue::default()),
            work_cv: Condvar::new(),
            idle_cv: Condvar::new(),
            capacity: capacity.max(1),
            active: AtomicUsize::new(0),
            max_active: AtomicUsize::new(0),
        });
        let handles: Vec<JoinHandle<()>> = (0..workers)
            .filter_map(|i| {
                let inner = inner.clone();
                spawn(i, Box::new(move || worker(inner))).ok()
            })
            .collect();
        if handles.is_empty() {
            lock(&inner.queue).shutdown = true;
        }
        Self {
            inner,
            workers: handles.len(),
            handles,
        }
    }

    /// Number of worker threads that were started. Zero means every job is refused.
    pub fn worker_count(&self) -> usize {
        self.workers
    }

    /// Wakers of futures that wait for queue space. Tests only (bounded-waiter guarantee).
    pub fn waiting_futures(&self) -> usize {
        lock(&self.inner.queue).space_waiters.len()
    }

    /// Runs `f` on a worker. The returned future also cancels `token` if dropped before completion.
    pub fn run<T: Send + 'static>(
        &self,
        token: CancelToken,
        f: impl FnOnce() -> PResult<T> + Send + 'static,
    ) -> Run<T> {
        let slot = Arc::new(Slot {
            state: Mutex::new(SlotState {
                value: None,
                sender_gone: false,
                waker: None,
            }),
        });
        let sender = Sender { slot: slot.clone() };
        let job: Job = Box::new(move || {
            let v = f();
            sender.send(v);
        });
        Run {
            inner: self.inner.clone(),
            job: Some(job),
            slot,
            guard: CancelOnDrop::new(token),
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            waiting: false,
        }
    }

    /// Highest number of jobs that ran at the same time (AT-5).
    pub fn max_active(&self) -> usize {
        self.inner.max_active.load(Ordering::SeqCst)
    }

    /// Blocks until no job is queued or running. Tests only.
    pub fn wait_idle(&self) {
        let mut q = lock(&self.inner.queue);
        while !q.jobs.is_empty() || self.inner.active.load(Ordering::SeqCst) > 0 {
            let (g, _) = self
                .inner
                .idle_cv
                .wait_timeout(q, std::time::Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner());
            q = g;
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        let discarded: Vec<Job> = {
            let mut q = lock(&self.inner.queue);
            q.shutdown = true;
            for (_, w) in q.space_waiters.drain(..) {
                w.wake();
            }
            q.jobs.drain(..).collect()
        };
        // Dropping the jobs drops their senders: their futures complete with `Unavailable`.
        drop(discarded);
        self.inner.work_cv.notify_all();
        // Workers finish their current job and exit. Not joined, so dropping never blocks on long I/O.
        self.handles.clear();
    }
}

fn worker(inner: Arc<Inner>) {
    loop {
        let job = {
            let mut q = lock(&inner.queue);
            loop {
                if let Some(j) = q.jobs.pop_front() {
                    for (_, w) in q.space_waiters.drain(..) {
                        w.wake();
                    }
                    // Counted as active while still holding the lock, so `wait_idle` never sees a gap.
                    let now = inner.active.fetch_add(1, Ordering::SeqCst) + 1;
                    inner.max_active.fetch_max(now, Ordering::SeqCst);
                    break Some(j);
                }
                if q.shutdown {
                    break None;
                }
                q = inner.work_cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let Some(job) = job else { return };
        // A job that panics must not kill the worker or leave the pool counting it as active. Its
        // sender is dropped while unwinding, so the future completes with `Unavailable`.
        let _ = catch_unwind(AssertUnwindSafe(job));
        inner.active.fetch_sub(1, Ordering::SeqCst);
        inner.idle_cv.notify_all();
    }
}

struct SlotState<T> {
    value: Option<PResult<T>>,
    sender_gone: bool,
    waker: Option<Waker>,
}

struct Slot<T> {
    state: Mutex<SlotState<T>>,
}

struct Sender<T> {
    slot: Arc<Slot<T>>,
}

impl<T> Sender<T> {
    fn send(self, v: PResult<T>) {
        let w = {
            let mut s = lock(&self.slot.state);
            s.value = Some(v);
            s.waker.take()
        };
        if let Some(w) = w {
            w.wake();
        }
        // `Drop` runs next and finds the value already set.
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        let w = {
            let mut s = lock(&self.slot.state);
            s.sender_gone = true;
            s.waker.take()
        };
        if let Some(w) = w {
            w.wake();
        }
    }
}

/// Future for one pooled operation.
pub struct Run<T> {
    inner: Arc<Inner>,
    job: Option<Job>,
    slot: Arc<Slot<T>>,
    guard: CancelOnDrop,
    /// Identifies this future in the list of waiters (set once it has waited for queue space).
    id: u64,
    waiting: bool,
}

static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

impl<T> Drop for Run<T> {
    fn drop(&mut self) {
        if self.waiting {
            let id = self.id;
            lock(&self.inner.queue)
                .space_waiters
                .retain(|(i, _)| *i != id);
        }
    }
}

impl<T> std::fmt::Debug for Run<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Run")
            .field("submitted", &self.job.is_none())
            .finish()
    }
}

impl<T> Future for Run<T> {
    type Output = PResult<T>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<PResult<T>> {
        let this = self.get_mut();
        if let Some(job) = this.job.take() {
            let mut q = lock(&this.inner.queue);
            if q.shutdown {
                this.guard.disarm();
                return Poll::Ready(Err(ProviderError::Unavailable(
                    "provider is shutting down".into(),
                )));
            }
            if q.jobs.len() >= this.inner.capacity {
                // One registration per future, however often it is polled. A new waker replaces the
                // old one (the task may have moved).
                match q.space_waiters.iter_mut().find(|(i, _)| *i == this.id) {
                    Some((_, w)) => {
                        if !w.will_wake(cx.waker()) {
                            *w = cx.waker().clone();
                        }
                    }
                    None => q.space_waiters.push((this.id, cx.waker().clone())),
                }
                this.waiting = true;
                drop(q);
                this.job = Some(job);
                return Poll::Pending;
            }
            q.jobs.push_back(job);
            drop(q);
            this.inner.work_cv.notify_one();
        }
        let mut s = lock(&this.slot.state);
        if let Some(v) = s.value.take() {
            drop(s);
            this.guard.disarm();
            return Poll::Ready(v);
        }
        if s.sender_gone {
            drop(s);
            this.guard.disarm();
            return Poll::Ready(Err(ProviderError::Unavailable(
                "worker stopped before finishing".into(),
            )));
        }
        s.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}
