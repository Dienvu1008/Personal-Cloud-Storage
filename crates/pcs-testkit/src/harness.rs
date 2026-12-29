//! Deterministic harness pieces for the application layer (M3.0): a manual clock that can jump in
//! both directions, an in-memory diagnostics sink, scripted platform restrictions and a bounded
//! multi-thread driver. Standard library only (no runtime, no timers).
use crate::exec::block_on;
use pcs_domain::Millis;
use pcs_ports::*;
use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::Mutex;

/// A clock that only moves when the test says so. Unlike `StepClock` it never advances by itself,
/// so a test controls retry and backoff timing exactly, including a jump backwards (fault row 17).
#[derive(Debug)]
pub struct ManualClock(AtomicI64);

impl ManualClock {
    pub fn new(start: Millis) -> Self {
        Self(AtomicI64::new(start))
    }
    pub fn set(&self, to: Millis) {
        self.0.store(to, Ordering::SeqCst);
    }
    pub fn advance(&self, ms: i64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> Millis {
        self.0.load(Ordering::SeqCst)
    }
}

/// Keeps every event, for assertions.
#[derive(Debug, Default)]
pub struct MemoryDiagnostics {
    events: Mutex<Vec<DiagEvent>>,
}

impl MemoryDiagnostics {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn events(&self) -> Vec<DiagEvent> {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn names(&self) -> Vec<&'static str> {
        self.events().iter().map(|e| e.name).collect()
    }
}

impl Diagnostics for MemoryDiagnostics {
    fn emit(&self, event: DiagEvent) {
        self.events
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(event);
    }
}

/// Platform restrictions set by the test.
#[derive(Debug, Default)]
pub struct ScriptedExecution(AtomicU32);

impl ScriptedExecution {
    pub fn new() -> Self {
        Self::default()
    }
    /// Sets the bit set of `SuspendReason` values that currently hold.
    pub fn set_reasons(&self, reasons: u32) {
        self.0.store(reasons, Ordering::SeqCst);
    }
}

impl PlatformExecution for ScriptedExecution {
    fn policy(&self) -> ExecutionPolicy {
        ExecutionPolicy {
            suspend_reasons: self.0.load(Ordering::SeqCst),
        }
    }
}

/// A registry of provider instances by id, for tests.
#[derive(Default)]
pub struct MapRegistry(Mutex<Vec<(pcs_domain::ProviderId, std::sync::Arc<dyn StorageProvider>)>>);

impl std::fmt::Debug for MapRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapRegistry").finish_non_exhaustive()
    }
}

impl MapRegistry {
    pub fn new() -> Self {
        Self::default()
    }
    /// Registers `p` for `id`, replacing an earlier instance (a provider reopened after a crash).
    pub fn add(&self, id: pcs_domain::ProviderId, p: std::sync::Arc<dyn StorageProvider>) {
        let mut g = self.0.lock().unwrap_or_else(|e| e.into_inner());
        g.retain(|(i, _)| *i != id);
        g.push((id, p));
    }
}

impl ProviderRegistry for MapRegistry {
    fn provider(&self, id: pcs_domain::ProviderId) -> Option<std::sync::Arc<dyn StorageProvider>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(i, _)| *i == id)
            .map(|(_, p)| p.clone())
    }
}

/// Runs `futures` on at most `max_threads` threads, each future driven to completion with
/// `block_on`, and returns the outputs in input order. This is the test stand-in for the
/// composition root's executor: the engine itself is runtime-free (decision E-1).
pub fn run_bounded<T, F>(max_threads: usize, futures: Vec<F>) -> Vec<T>
where
    T: Send,
    F: Future<Output = T> + Send,
{
    let n = futures.len();
    let queue: Mutex<VecDeque<(usize, F)>> = Mutex::new(futures.into_iter().enumerate().collect());
    let results: Mutex<Vec<Option<T>>> = Mutex::new((0..n).map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..max_threads.clamp(1, n.max(1)) {
            s.spawn(|| loop {
                let job = queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
                let Some((i, fut)) = job else { return };
                let out = block_on(fut);
                results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(out);
            });
        }
    });
    results
        .into_inner()
        .unwrap_or_else(|e| e.into_inner())
        .into_iter()
        .flatten()
        .collect()
}
