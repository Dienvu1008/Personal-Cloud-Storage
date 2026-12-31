//! A store wrapper that times every transaction at the call site (M3.6 HD-2, M3.8 profiling).
use pcs_ports::*;
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Work<'a> = &'a mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>;

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    /// Entry of the call until the closure starts: waiting for the connection and `BEGIN`.
    pub wait: Duration,
    /// The closure itself.
    pub hold: Duration,
    /// After the closure: commit.
    pub tail: Duration,
}

/// Times every transaction. The numbers come from the call site, so they include the mutex wait.
pub struct Timed<'a> {
    inner: &'a dyn Store,
    pub reads: Mutex<Vec<Sample>>,
    pub writes: Mutex<Vec<Sample>>,
}
impl<'a> Timed<'a> {
    pub fn new(inner: &'a dyn Store) -> Self {
        Self {
            inner,
            reads: Mutex::default(),
            writes: Mutex::default(),
        }
    }
    fn run(
        sink: &Mutex<Vec<Sample>>,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
        call: &mut dyn FnMut(Work<'_>) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        let t0 = Instant::now();
        let (mut entered, mut left) = (None, None);
        let r = call(&mut |repos| {
            entered = Some(Instant::now());
            let r = f(repos);
            left = Some(Instant::now());
            r
        });
        let end = Instant::now();
        if let (Some(a), Some(b)) = (entered, left) {
            sink.lock().unwrap().push(Sample {
                wait: a - t0,
                hold: b - a,
                tail: end - b,
            });
        }
        r
    }
}
impl Store for Timed<'_> {
    fn read(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        Self::run(&self.reads, f, &mut |g| self.inner.read(g))
    }
    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        Self::run(&self.writes, f, &mut |g| self.inner.write(g))
    }
    fn write_rederivable(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        Self::run(&self.writes, f, &mut |g| self.inner.write_rederivable(g))
    }
}
