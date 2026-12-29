//! Shared helpers for the Local Disk integration tests. Standard library and testkit only.
#![allow(dead_code)] // each test binary uses a different subset

use pcs_domain::storage::ProviderLocator;
use pcs_domain::StorageObjectId;
use pcs_infra_localdisk::locator::{hex, Locator, MANAGED_OBJECTS_DIR};
use pcs_infra_localdisk::provider::{README, RESERVED_MARKER, TMP_DIR};
use pcs_infra_localdisk::{
    ChunkHook, IoHooks, LocalDiskConfig, LocalDiskProvider, NoHooks, RecoveryReport, RootKind,
};
use pcs_ports::*;
use pcs_testkit::{block_on, TestDir};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const WAIT: Duration = Duration::from_secs(30);

pub fn oid(n: u8) -> StorageObjectId {
    let mut b = [0x11u8; 16];
    b[15] = n;
    StorageObjectId::from_bytes(b)
}

pub fn ctx(name: &str) -> OpContext {
    OpContext::new(name, name)
}

pub fn managed_root(dir: &TestDir) -> PathBuf {
    dir.path().join("root")
}

pub fn open_with(
    root: &Path,
    cfg: LocalDiskConfig,
    hooks: Arc<dyn IoHooks>,
) -> (LocalDiskProvider, RecoveryReport) {
    LocalDiskProvider::open(root, RootKind::Managed, cfg, hooks)
        .unwrap_or_else(|e| panic!("open {}: {e}", root.display()))
}

pub fn open_managed(dir: &TestDir) -> LocalDiskProvider {
    open_with(
        &managed_root(dir),
        LocalDiskConfig::default(),
        Arc::new(NoHooks),
    )
    .0
}

/// Deterministic content of `len` bytes, different per `seed`.
pub fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| ((i % 251) as u8).wrapping_add(seed.wrapping_mul(31)))
        .collect()
}

pub fn put_req(dir: &TestDir, n: u8, bytes: &[u8], marker: &str) -> PutRequest {
    let src = dir.write(&format!("src/{n}-{marker}.bin"), bytes);
    PutRequest {
        object_id: oid(n),
        source_path: src,
        expected_size: bytes.len() as u64,
        marker: marker.into(),
        hints: None,
        resume: None,
    }
}

pub fn put_ok(p: &LocalDiskProvider, req: PutRequest) -> (ProviderLocator, u64, Sha256Digest) {
    match block_on(p.put(req, ctx("put"))) {
        Ok(PutOutcome::Stored {
            locator,
            stored_size,
            payload_hash,
        }) => (locator, stored_size, payload_hash),
        other => panic!("put failed: {other:?}"),
    }
}

pub fn get_to(p: &LocalDiskProvider, loc: &ProviderLocator, temp: &Path) -> PResult<GetOutcome> {
    block_on(p.get(
        GetRequest {
            locator: loc.clone(),
            temp_path: temp.to_path_buf(),
            resume: None,
        },
        ctx("get"),
    ))
}

/// Independent SHA-256 (straight from `sha2`, not through the provider's streaming code).
pub fn sha256(bytes: &[u8]) -> Sha256Digest {
    use sha2::{Digest, Sha256};
    let out = Sha256::digest(bytes);
    let mut a = [0u8; 32];
    a.copy_from_slice(&out);
    Sha256Digest(a)
}

pub use pcs_domain::Sha256Digest;

/// Files left in `.pcs-tmp/` other than the ownership marker and README.
pub fn tmp_leftovers(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(TMP_DIR))
        .unwrap_or_else(|e| panic!("{e}"))
        .map(|e| e.unwrap_or_else(|e| panic!("{e}")).file_name())
        .filter(|n| n != RESERVED_MARKER && n != README)
        .map(|n| n.to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Every file under `objects/` (objects and sidecars), relative names, sorted.
pub fn object_files(root: &Path) -> Vec<String> {
    let mut v = Vec::new();
    let objects = root.join(MANAGED_OBJECTS_DIR);
    for shard in std::fs::read_dir(objects).unwrap_or_else(|e| panic!("{e}")) {
        let shard = shard.unwrap_or_else(|e| panic!("{e}"));
        if !shard.path().is_dir() {
            continue;
        }
        for f in std::fs::read_dir(shard.path()).unwrap_or_else(|e| panic!("{e}")) {
            v.push(
                f.unwrap_or_else(|e| panic!("{e}"))
                    .file_name()
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    v.sort();
    v
}

/// Path of a committed managed object, for tests that tamper with stored bytes.
pub fn object_path(root: &Path, loc: &ProviderLocator) -> PathBuf {
    match Locator::decode(loc).unwrap_or_else(|e| panic!("{e}")) {
        Locator::Managed(id) => {
            let h = hex(&id);
            root.join(MANAGED_OBJECTS_DIR)
                .join(&h[..2])
                .join(format!("{h}.obj"))
        }
        other => panic!("not a managed locator: {other:?}"),
    }
}

pub fn list_all(p: &LocalDiskProvider, limit: usize) -> Vec<ProviderObjectMetadata> {
    let mut out = Vec::new();
    let mut cursor = None;
    for _ in 0..10_000 {
        let page = block_on(p.list_objects(
            ListRequest {
                cursor: cursor.clone(),
                limit,
            },
            ctx("list"),
        ))
        .unwrap_or_else(|e| panic!("list: {e}"));
        out.extend(page.items);
        match page.next {
            Some(c) => cursor = Some(c),
            None => return out,
        }
    }
    panic!("listing did not terminate");
}

#[derive(Debug, Default)]
struct PauseState {
    reached: bool,
    released: bool,
}

/// Test hooks: inject an I/O error at the n-th hit of a named point, and pause before chunk n.
#[derive(Debug, Default)]
pub struct TestHooks {
    fail: Mutex<Vec<(&'static str, usize, std::io::ErrorKind)>>,
    hits: Mutex<HashMap<&'static str, usize>>,
    pause_before_chunk: Mutex<Option<usize>>,
    chunks: AtomicUsize,
    pause: Mutex<PauseState>,
    cv: Condvar,
}

impl TestHooks {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    /// The `nth` (1-based) hit of `point` returns an error of `kind`. Rules accumulate.
    pub fn fail_at(&self, point: &'static str, nth: usize, kind: std::io::ErrorKind) {
        self.fail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((point, nth, kind));
    }
    /// How often `point` was reached.
    pub fn hits(&self, point: &'static str) -> usize {
        self.hits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(point)
            .copied()
            .unwrap_or(0)
    }
    /// The worker blocks before reading chunk `n` (1-based, counted across all operations).
    pub fn pause_before_chunk(&self, n: usize) {
        *self
            .pause_before_chunk
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(n);
    }
    pub fn chunks(&self) -> usize {
        self.chunks.load(Ordering::SeqCst)
    }
    /// Waits until a worker is blocked at the pause point.
    pub fn wait_reached(&self) {
        let start = Instant::now();
        let mut s = self.pause.lock().unwrap_or_else(|e| e.into_inner());
        while !s.reached {
            assert!(start.elapsed() < WAIT, "pause point never reached");
            s = self
                .cv
                .wait_timeout(s, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    pub fn release(&self) {
        self.pause
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .released = true;
        self.cv.notify_all();
    }
}

impl ChunkHook for TestHooks {
    fn before_chunk(&self) {
        let n = self.chunks.fetch_add(1, Ordering::SeqCst) + 1;
        let target = *self
            .pause_before_chunk
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if target != Some(n) {
            return;
        }
        let start = Instant::now();
        let mut s = self.pause.lock().unwrap_or_else(|e| e.into_inner());
        s.reached = true;
        self.cv.notify_all();
        while !s.released {
            if start.elapsed() > WAIT {
                return; // never hang the test binary
            }
            s = self
                .cv
                .wait_timeout(s, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
}

impl IoHooks for TestHooks {
    fn inject(&self, point: &'static str) -> Option<std::io::Error> {
        let count = {
            let mut h = self.hits.lock().unwrap_or_else(|e| e.into_inner());
            let c = h.entry(point).or_insert(0);
            *c += 1;
            *c
        };
        self.fail
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .find(|(p, nth, _)| *p == point && *nth == count)
            .map(|(_, _, kind)| (*kind).into())
    }
}

type Race = Option<(&'static str, PathBuf, Vec<u8>)>;

/// Hooks for deterministic race tests. At a named point, "another process" creates a file
/// (create-new, like a real writer), or an injected failure is returned, or every rename reports
/// "not same device". The file operations around the hook are real.
#[derive(Debug, Default)]
pub struct RaceHooks {
    race: Mutex<Race>,
    fail: Mutex<Option<&'static str>>,
    cross: std::sync::atomic::AtomicBool,
}

impl RaceHooks {
    /// At `point`, another process creates `path` with `bytes`.
    pub fn arm_race(&self, point: &'static str, path: PathBuf, bytes: &[u8]) {
        *self.race.lock().unwrap_or_else(|e| e.into_inner()) = Some((point, path, bytes.to_vec()));
    }
    pub fn fail_once(&self, point: &'static str) {
        *self.fail.lock().unwrap_or_else(|e| e.into_inner()) = Some(point);
    }
    pub fn cross_volume(&self, on: bool) {
        self.cross.store(on, Ordering::SeqCst);
    }
}

impl ChunkHook for RaceHooks {}
impl IoHooks for RaceHooks {
    fn inject(&self, point: &'static str) -> Option<std::io::Error> {
        use std::io::Write;
        let fire = {
            let mut g = self.race.lock().unwrap_or_else(|e| e.into_inner());
            if g.as_ref().is_some_and(|(p, _, _)| *p == point) {
                g.take()
            } else {
                None
            }
        };
        if let Some((_, path, bytes)) = fire {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap_or_else(|e| panic!("race hook: {e}"));
            f.write_all(&bytes).unwrap_or_else(|e| panic!("{e}"));
            f.sync_all().unwrap_or_else(|e| panic!("{e}"));
        }
        {
            let mut g = self.fail.lock().unwrap_or_else(|e| e.into_inner());
            if *g == Some(point) {
                *g = None;
                return Some(std::io::Error::other("injected failure"));
            }
        }
        (point == "ld.move.rename" && self.cross.load(Ordering::SeqCst))
            .then(|| std::io::ErrorKind::CrossesDevices.into())
    }
}

/// Failpoints that request cancellation of `token` when `point` is reached, without crashing.
#[derive(Debug)]
pub struct CancelAt {
    pub point: &'static str,
    pub token: CancelToken,
}

impl Failpoints for CancelAt {
    fn hit(&self, name: &'static str) -> Result<(), Crash> {
        if name == self.point {
            self.token.cancel();
        }
        Ok(())
    }
}
