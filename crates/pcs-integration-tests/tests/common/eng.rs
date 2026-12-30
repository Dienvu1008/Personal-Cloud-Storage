//! The shared world of the engine tests (M3.3, M3.4): a real SQLite catalog, a provider, a manual clock.
use super::*;
use pcs_application::transfer::*;
use pcs_domain::enums::*;
use pcs_domain::transfer::TransferJob;
use pcs_domain::{AccountId, AssetId, JobId, ProviderId, StorageObjectId};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskFiles, LocalDiskProvider, RootKind};
use pcs_ports::*;
use pcs_testkit::*;
use std::path::PathBuf;
use std::sync::Arc;

pub struct W {
    // Drop order: the engine and providers go before the folders and the database.
    pub engine: Engine,
    pub registry: MapRegistry,
    pub files: Arc<dyn LocalFiles>,
    pub platform: ScriptedExecution,
    pub diag: MemoryDiagnostics,
    pub clock: ManualClock,
    pub fake: Arc<FakeProvider>,
    pub hook: Arc<RaceHook>,
    pub cat: CatEnv,
    pub work: TestDir,
}

pub const T0: i64 = 1_000_000;

pub fn world_with(disk: bool, tweak: impl FnOnce(&mut EngineConfig)) -> W {
    let cat = cat_env();
    let work = TestDir::new("pcs-it-eng");
    let registry = MapRegistry::new();
    let fake = Arc::new(FakeProvider::new());
    let hook = Arc::new(RaceHook::default());
    let files: Arc<dyn LocalFiles> = if disk {
        let cfg = LocalDiskConfig::default();
        let (p, _) = LocalDiskProvider::open(
            &work.path().join("root"),
            RootKind::Managed,
            cfg.clone(),
            hook.clone(),
        )
        .unwrap();
        registry.add(cat.provider, Arc::new(p));
        Arc::new(LocalDiskFiles::new(&cfg, hook.clone()))
    } else {
        registry.add(cat.provider, fake.clone());
        Arc::new(FakeLocalFiles)
    };
    let mut cfg = EngineConfig::new("engine-1");
    tweak(&mut cfg);
    W {
        engine: Engine::new(cfg),
        registry,
        files,
        platform: ScriptedExecution::new(),
        diag: MemoryDiagnostics::new(),
        clock: ManualClock::new(T0),
        fake,
        hook,
        cat,
        work,
    }
}

pub fn fake_world() -> W {
    world_with(false, |_| {})
}
pub fn disk_world() -> W {
    world_with(true, |_| {})
}

pub fn ctx() -> OpContext {
    OpContext::new("eng", "eng")
}

pub fn data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| ((i % 251) as u8).wrapping_add(seed))
        .collect()
}

impl W {
    /// A new process: a fresh engine with another instance id, over the same database, providers and folders.
    pub fn restart(&mut self, instance: &str) {
        self.engine = Engine::new(EngineConfig::new(instance));
    }
    pub fn env(&self) -> EngineEnv<'_> {
        EngineEnv {
            store: &self.cat.store,
            clock: &self.clock,
            ids: &self.cat.ids,
            providers: &self.registry,
            files: &*self.files,
            platform: &self.platform,
            diag: &self.diag,
        }
    }
    pub fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        self.work.write(&format!("src/{name}"), bytes)
    }
    pub fn asset(&self, name: &str, bytes: &[u8]) -> (AssetId, PathBuf) {
        let src = self.source(name, bytes);
        let id = block_on(self.engine.prepare_upload(
            &self.env(),
            self.cat.owner,
            src.clone(),
            name,
            ctx(),
        ))
        .unwrap();
        (id, src)
    }
    pub fn upload(&self, name: &str, bytes: &[u8], priority: i32) -> JobId {
        let (a, src) = self.asset(name, bytes);
        self.engine
            .enqueue_upload(&self.env(), a, self.cat.provider, src, priority)
            .unwrap()
            .job()
            .job_id
    }
    pub fn job(&self, id: JobId) -> TransferJob {
        with_read(&self.cat.store, |r| r.get_job(id))
            .unwrap()
            .unwrap()
    }
    pub fn events(&self, id: JobId) -> Vec<String> {
        with_read(&self.cat.store, |r| r.job_events(id))
            .unwrap()
            .into_iter()
            .map(|e| e.0)
            .collect()
    }
    pub fn objects(&self) -> Vec<pcs_domain::storage::StorageObject> {
        self.cat.snapshot().storage_objects
    }
    pub fn conflicts(&self) -> Vec<ConflictKind> {
        with_read(&self.cat.store, |r| r.open_conflicts())
            .unwrap()
            .into_iter()
            .map(|c| c.kind)
            .collect()
    }
    /// One scheduling round: policy, plan, exhausted jobs, then the planned jobs on `threads` threads.
    pub fn round(&self, threads: usize) -> Vec<(JobId, RunOutcome)> {
        let env = self.env();
        self.engine.apply_platform_policy(&env).unwrap();
        let plan = self.engine.plan(&env).unwrap();
        self.engine.apply_exhausted(&env, &plan.exhausted).unwrap();
        let ids: Vec<JobId> = plan.settle.iter().chain(&plan.run).copied().collect();
        let futs: Vec<_> = ids
            .iter()
            .map(|id| self.engine.run_job(&env, *id, ctx()))
            .collect();
        ids.into_iter()
            .zip(run_bounded(threads, futs))
            .map(|(i, r)| (i, r.unwrap()))
            .collect()
    }
    /// Rounds until nothing is left to start (retries wait for the clock, so this stops there).
    pub fn drive(&self, threads: usize) -> Vec<(JobId, RunOutcome)> {
        let mut all = Vec::new();
        for _ in 0..60 {
            let r = self.round(threads);
            if r.is_empty() {
                return all;
            }
            all.extend(r);
        }
        panic!("the engine did not settle: {all:?}");
    }
    pub fn run(&self, id: JobId) -> RunOutcome {
        block_on(self.engine.run_job(&self.env(), id, ctx())).unwrap()
    }
    pub fn read_back(&self, o: StorageObjectId, name: &str) -> Vec<u8> {
        let obj = self.cat.object(o);
        let temp = self.work.path().join(name);
        let p = self.registry.provider(obj.provider_id).unwrap();
        block_on(p.get(
            GetRequest {
                locator: obj.locator.unwrap(),
                temp_path: temp.clone(),
                resume: None,
            },
            ctx(),
        ))
        .unwrap();
        std::fs::read(temp).unwrap()
    }
}

// ---- more than one provider (M3.5, M3.6)
pub fn pid(n: u8) -> ProviderId {
    ProviderId::from_bytes([0xB0 + n; 16])
}

pub fn add_row(w: &W, p: ProviderId, n: u8) {
    with_write(&w.cat.store, |r| {
        super::insert_provider_row(r, w.cat.owner, AccountId::from_bytes([0xB8 + n; 16]), p)
    })
    .unwrap();
}

/// A second Local Disk managed root as provider 1.
pub fn add_disk(w: &W) -> ProviderId {
    let p = pid(1);
    add_row(w, p, 1);
    let (prov, _) = LocalDiskProvider::open(
        &w.work.path().join("root2"),
        RootKind::Managed,
        LocalDiskConfig::default(),
        w.hook.clone(),
    )
    .unwrap();
    w.registry.add(p, Arc::new(prov));
    p
}

/// A second scripted fake as provider 1.
pub fn add_fake(w: &W) -> (ProviderId, Arc<FakeProvider>) {
    let (p, f) = (pid(1), Arc::new(FakeProvider::new()));
    add_row(w, p, 1);
    w.registry.add(p, f.clone());
    (p, f)
}
