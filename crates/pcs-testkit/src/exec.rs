//! Executor-free async test support (AT-1, AT-6). Standard library only.
use std::future::Future;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

struct ThreadWaker(Thread);
impl Wake for ThreadWaker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.0.unpark();
    }
}

/// Drives a future to completion on the current thread. Parks between polls (no busy loop).
pub fn block_on<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(v) => return v,
            Poll::Pending => thread::park(),
        }
    }
}

/// A waker that counts `wake` calls, for asserting wake-up behavior (AT-6).
#[derive(Debug, Default)]
pub struct CountingWaker {
    count: AtomicUsize,
}
impl CountingWaker {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    pub fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}
impl Wake for CountingWaker {
    fn wake(self: Arc<Self>) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.count.fetch_add(1, Ordering::SeqCst);
    }
}

/// Polls a future once with the given waker.
pub fn poll_once<F: Future + Unpin>(fut: &mut F, waker: &Arc<CountingWaker>) -> Poll<F::Output> {
    let w = Waker::from(waker.clone());
    let mut cx = Context::from_waker(&w);
    std::pin::Pin::new(fut).poll(&mut cx)
}

#[derive(Debug, Default)]
struct GateState {
    open: bool,
    wakers: Vec<Waker>,
}

/// A one-shot gate for deterministic interleavings: `wait()` stays pending until `open()`.
#[derive(Clone, Debug, Default)]
pub struct Gate(Arc<Mutex<GateState>>);

impl Gate {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn open(&self) {
        let wakers = {
            let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
            s.open = true;
            std::mem::take(&mut s.wakers)
        };
        for w in wakers {
            w.wake();
        }
    }
    pub fn is_open(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).open
    }
    pub fn wait(&self) -> GateWait {
        GateWait(self.clone())
    }
}

#[derive(Debug)]
pub struct GateWait(Gate);
impl Future for GateWait {
    type Output = ();
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let mut s = (self.0).0.lock().unwrap_or_else(|e| e.into_inner());
        if s.open {
            Poll::Ready(())
        } else {
            s.wakers.push(cx.waker().clone());
            Poll::Pending
        }
    }
}
