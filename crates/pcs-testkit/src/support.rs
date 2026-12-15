//! Deterministic effects and a std-only temporary directory (replaces `tempfile`, U-2 not approved).
use pcs_domain::Millis;
use pcs_ports::{Clock, Crash, Failpoints, IdGenerator};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::Mutex;

/// A unique directory under the system temp directory, removed (best effort) on drop.
#[derive(Debug)]
pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let path = std::env::temp_dir().join(format!(
            "pcs-test-{label}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("cannot create test dir {}: {e}", path.display()));
        Self { path }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Writes a file (creating parents) and returns its path.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> PathBuf {
        let p = self.path.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap_or_else(|e| panic!("{e}"));
        }
        std::fs::write(&p, bytes).unwrap_or_else(|e| panic!("write {}: {e}", p.display()));
        p
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Ids 1, 2, 3, ... as 16-byte big-endian values, optionally offset to keep test data apart.
#[derive(Debug)]
pub struct SeqIds {
    next: AtomicU64,
    prefix: u64,
}
impl SeqIds {
    pub fn new(prefix: u64) -> Self {
        Self {
            next: AtomicU64::new(1),
            prefix,
        }
    }
}
impl IdGenerator for SeqIds {
    fn new_id(&self) -> [u8; 16] {
        let n = self.next.fetch_add(1, Ordering::SeqCst);
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&self.prefix.to_be_bytes());
        b[8..].copy_from_slice(&n.to_be_bytes());
        b
    }
}

/// A clock that advances by one millisecond per read, starting at `start`.
#[derive(Debug)]
pub struct StepClock(AtomicI64);
impl StepClock {
    pub fn new(start: Millis) -> Self {
        Self(AtomicI64::new(start))
    }
}
impl Clock for StepClock {
    fn now_ms(&self) -> Millis {
        self.0.fetch_add(1, Ordering::SeqCst)
    }
}

/// Failpoints that simulate a crash at chosen names and record every point reached.
#[derive(Debug, Default)]
pub struct ScriptedFailpoints {
    crash_at: Mutex<BTreeSet<&'static str>>,
    hits: Mutex<Vec<&'static str>>,
}
impl ScriptedFailpoints {
    pub fn crash_at(names: &[&'static str]) -> Self {
        Self {
            crash_at: Mutex::new(names.iter().copied().collect()),
            hits: Mutex::default(),
        }
    }
    pub fn hits(&self) -> Vec<&'static str> {
        self.hits.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}
impl Failpoints for ScriptedFailpoints {
    fn hit(&self, name: &'static str) -> Result<(), Crash> {
        self.hits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(name);
        if self
            .crash_at
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(name)
        {
            Err(Crash(name))
        } else {
            Ok(())
        }
    }
}
