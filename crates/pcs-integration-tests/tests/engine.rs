//! The transfer engine (M3.3): EN-1 to EN-15 and the basic reconcile paths, on a real SQLite
//! catalog. Real Local Disk roots for the end-to-end paths, the scripted `FakeProvider` for faults,
//! a manual clock for retries. No async runtime anywhere: a bounded thread driver stands in for it.
mod common;

use common::*;
use pcs_application::transfer::*;
use pcs_domain::enums::*;
use pcs_domain::transfer::{SuspendReason, TransferJob};
use pcs_domain::{AssetId, JobId, StorageObjectId};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskFiles, LocalDiskProvider, RootKind};
use pcs_ports::*;
use pcs_testkit::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

struct W {
    // Drop order: the engine and providers go before the folders and the database.
    engine: Engine,
    registry: MapRegistry,
    files: Arc<dyn LocalFiles>,
    platform: ScriptedExecution,
    diag: MemoryDiagnostics,
    clock: ManualClock,
    fake: Arc<FakeProvider>,
    hook: Arc<RaceHook>,
    cat: CatEnv,
    work: TestDir,
}

const T0: i64 = 1_000_000;

fn world_with(disk: bool, tweak: impl FnOnce(&mut EngineConfig)) -> W {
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

fn fake_world() -> W {
    world_with(false, |_| {})
}
fn disk_world() -> W {
    world_with(true, |_| {})
}

fn ctx() -> OpContext {
    OpContext::new("eng", "eng")
}

fn data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| ((i % 251) as u8).wrapping_add(seed))
        .collect()
}

impl W {
    fn env(&self) -> EngineEnv<'_> {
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
    fn source(&self, name: &str, bytes: &[u8]) -> PathBuf {
        self.work.write(&format!("src/{name}"), bytes)
    }
    fn asset(&self, name: &str, bytes: &[u8]) -> (AssetId, PathBuf) {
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
    fn upload(&self, name: &str, bytes: &[u8], priority: i32) -> JobId {
        let (a, src) = self.asset(name, bytes);
        self.engine
            .enqueue_upload(&self.env(), a, self.cat.provider, src, priority)
            .unwrap()
            .job()
            .job_id
    }
    fn job(&self, id: JobId) -> TransferJob {
        with_read(&self.cat.store, |r| r.get_job(id))
            .unwrap()
            .unwrap()
    }
    fn events(&self, id: JobId) -> Vec<String> {
        with_read(&self.cat.store, |r| r.job_events(id))
            .unwrap()
            .into_iter()
            .map(|e| e.0)
            .collect()
    }
    fn objects(&self) -> Vec<pcs_domain::storage::StorageObject> {
        self.cat.snapshot().storage_objects
    }
    fn conflicts(&self) -> Vec<ConflictKind> {
        with_read(&self.cat.store, |r| r.open_conflicts())
            .unwrap()
            .into_iter()
            .map(|c| c.kind)
            .collect()
    }
    /// One scheduling round: policy, plan, exhausted jobs, then the planned jobs on `threads` threads.
    fn round(&self, threads: usize) -> Vec<(JobId, RunOutcome)> {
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
    fn drive(&self, threads: usize) -> Vec<(JobId, RunOutcome)> {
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
    fn run(&self, id: JobId) -> RunOutcome {
        block_on(self.engine.run_job(&self.env(), id, ctx())).unwrap()
    }
    fn read_back(&self, o: StorageObjectId, name: &str) -> Vec<u8> {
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

// ------------------------------------------------------------------ EN-1: idempotent job creation

#[test]
fn en1_one_active_job_per_key_even_under_concurrent_creation() {
    let w = fake_world();
    let (asset, src) = w.asset("a.bin", &data(1000, 1));
    let first = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src.clone(), 0)
        .unwrap();
    assert!(matches!(first, EnqueueOutcome::Created(_)));
    let again = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src.clone(), 0)
        .unwrap();
    assert_eq!(again, EnqueueOutcome::Existing(first.job().clone()));

    // Racing creators of one key: exactly one job exists afterwards.
    let (asset2, src2) = w.asset("b.bin", &data(1000, 2));
    let barrier = std::sync::Barrier::new(8);
    let results: Vec<EnqueueOutcome> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let (w, b, src2) = (&w, &barrier, src2.clone());
                s.spawn(move || {
                    b.wait();
                    w.engine
                        .enqueue_upload(&w.env(), asset2, w.cat.provider, src2, 0)
                        .unwrap()
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, EnqueueOutcome::Created(_)))
            .count(),
        1
    );
    let ids: std::collections::HashSet<_> = results.iter().map(|r| r.job().job_id).collect();
    assert_eq!(ids.len(), 1, "everyone got the same job");
    let active = with_read(&w.cat.store, |r| r.active_jobs()).unwrap();
    assert_eq!(active.len(), 2);

    // After the upload finished the version is stored: a second upload is refused.
    w.drive(2);
    let r = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src, 0);
    assert_eq!(r, Err(EngineError::AlreadyOnProvider));
    // Unknown asset and unhashed asset are refused.
    assert_eq!(
        w.engine.enqueue_upload(
            &w.env(),
            AssetId::from_bytes([0xEE; 16]),
            w.cat.provider,
            PathBuf::from("x"),
            0
        ),
        Err(EngineError::NotFound("asset"))
    );
}

// ------------------------------------------------------------------ EN-2: upload end to end

#[test]
fn en2_upload_to_a_real_root_is_verified_only_after_a_read_back() {
    let w = disk_world();
    let bytes = data(3 * 1024 * 1024 + 5, 7);
    let (asset, src) = w.asset("big.bin", &bytes);
    let job = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src, 0)
        .unwrap()
        .job()
        .job_id;
    assert!(w.objects().is_empty(), "nothing exists before the job runs");

    let out = w.drive(2);
    assert_eq!(out, vec![(job, RunOutcome::Completed)]);
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.remote_outcome, j.progress_bytes),
        (
            Lifecycle::Completed,
            RemoteOutcome::ConfirmedPresent,
            j.total_bytes
        )
    );
    assert_eq!(
        w.events(job),
        [
            "Created",
            "Schedule",
            "PreflightOk",
            "ProviderBegan",
            "ProviderStored",
            "VerifyOk"
        ]
    );
    let objs = w.objects();
    assert_eq!(objs.len(), 1);
    let o = &objs[0];
    assert_eq!(
        (o.state, o.verification, o.encryption_mode),
        (
            ObjectState::Present,
            Verification::VerifiedHash,
            EncryptionMode::None
        )
    );
    assert_eq!(o.payload_hash, Some(o.plaintext_hash), "INV-21");
    assert_eq!(
        o.intent_marker,
        format!(
            "pcs-up-{}",
            job.as_bytes()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        )
    );
    assert_eq!(
        w.read_back(o.storage_object_id, "rb.tmp"),
        bytes,
        "identical bytes"
    );
    let a = w
        .cat
        .snapshot()
        .assets
        .into_iter()
        .find(|a| a.asset_id == asset)
        .unwrap();
    assert_eq!(
        a.status,
        AssetStatus::Active,
        "importing until the first verified copy exists"
    );
}

#[test]
fn en2b_a_copy_is_not_verified_until_the_read_back_succeeds() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(5000, 3), 0);
    w.fake
        .push_fault(FakeFault::FailNextVerify(ProviderError::Retryable(
            "blip".into(),
        )));
    let out = w.round(1);
    assert!(matches!(out[0].1, RunOutcome::Retry { .. }), "{out:?}");
    let o = &w.objects()[0];
    assert_eq!(
        (o.state, o.verification),
        (ObjectState::Present, Verification::Unverified),
        "INV-07: stored is not verified"
    );
    assert_eq!(w.job(job).remote_outcome, RemoteOutcome::ConfirmedPresent);
    // The retry verifies; it does not upload again.
    w.clock.advance(60_000);
    assert_eq!(w.drive(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(w.objects()[0].verification, Verification::VerifiedHash);
    let puts = w.fake.calls().iter().filter(|c| **c == "put").count();
    assert_eq!(puts, 1, "one upload, two verifications");
}

// ------------------------------------------------------------------ EN-3: preflight

#[test]
fn en3_a_file_over_the_providers_limit_is_refused_before_any_byte_moves() {
    let w = fake_world();
    w.fake.set_max_object_size(Some(10));
    let job = w.upload("a.bin", &[7u8; 11], 0);
    assert_eq!(
        w.drive(1),
        vec![(
            job,
            RunOutcome::Failed {
                code: "TOO_LARGE".into()
            }
        )]
    );
    assert!(
        !w.fake.calls().contains(&"put"),
        "no transfer started (INV-27)"
    );
    assert!(w
        .objects()
        .iter()
        .all(|o| o.state != ObjectState::Present && o.state != ObjectState::Pending));
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.failure),
        (Lifecycle::Failed, FailureClass::Permanent)
    );
    // A source that changed since it was hashed is refused too, before the transfer.
    let (asset, src) = w.asset("b.bin", &[1u8; 5]);
    let job2 = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    std::fs::write(&src, [1u8; 6]).unwrap();
    assert_eq!(
        w.drive(1),
        vec![(
            job2,
            RunOutcome::Failed {
                code: "SOURCE_CHANGED".into()
            }
        )]
    );
    std::fs::remove_file(&src).unwrap();
    let (asset3, src3) = w.asset("c.bin", &[1u8; 5]);
    let job3 = w
        .engine
        .enqueue_upload(&w.env(), asset3, w.cat.provider, src3.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    std::fs::remove_file(&src3).unwrap();
    assert_eq!(
        w.drive(1),
        vec![(
            job3,
            RunOutcome::Failed {
                code: "SOURCE_MISSING".into()
            }
        )]
    );
}

// ------------------------------------------------------------------ EN-4: download

#[test]
fn en4_download_publishes_without_replacing_and_leaves_no_partial_file() {
    let w = disk_world();
    let bytes = data(700_000, 4);
    w.upload("a.bin", &bytes, 0);
    w.drive(1);
    let obj = w.objects()[0].storage_object_id;
    let out_dir = w.work.path().join("out");
    std::fs::create_dir(&out_dir).unwrap();
    let target = out_dir.join("copy.bin");

    let job = w
        .engine
        .enqueue_download(&w.env(), obj, target.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(w.drive(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert_eq!(names(&out_dir), ["copy.bin"], "no .pcs-part left");

    // The target exists now: a second download fails, records a conflict and leaves the file alone.
    let job2 = w
        .engine
        .enqueue_download(&w.env(), obj, target.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            job2,
            RunOutcome::Failed {
                code: "TARGET_EXISTS".into()
            }
        )]
    );
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert!(w.conflicts().contains(&ConflictKind::NameCollision));
    assert_eq!(names(&out_dir), ["copy.bin"]);

    // Another process creates the target between the check and the publication (M2.6a race).
    let racy = out_dir.join("racy.bin");
    w.hook.arm("ld.files.publish", racy.clone(), b"FOREIGN");
    let job3 = w
        .engine
        .enqueue_download(&w.env(), obj, racy.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            job3,
            RunOutcome::Failed {
                code: "TARGET_EXISTS".into()
            }
        )]
    );
    assert_eq!(
        std::fs::read(&racy).unwrap(),
        b"FOREIGN",
        "the other file is untouched"
    );
    assert_eq!(
        names(&out_dir),
        ["copy.bin", "racy.bin"],
        "the partial copy was removed"
    );

    // A missing directory is reported, not created.
    let nodir = out_dir.join("no-such").join("x.bin");
    let job4 = w
        .engine
        .enqueue_download(&w.env(), obj, nodir, 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            job4,
            RunOutcome::Failed {
                code: "TARGET_DIR_MISSING".into()
            }
        )]
    );
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn a_failed_download_leaves_nothing_and_a_damaged_copy_is_never_delivered() {
    let w = fake_world();
    w.upload("a.bin", &data(4000, 5), 0);
    w.drive(1);
    let obj = w.objects()[0].storage_object_id;
    let dir = w.work.path().join("out");
    std::fs::create_dir(&dir).unwrap();
    // A damaged copy: the downloaded bytes do not match the recorded hash.
    w.fake
        .corrupt_object(&w.objects()[0].locator.clone().unwrap());
    let job = w
        .engine
        .enqueue_download(&w.env(), obj, dir.join("x.bin"), 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            job,
            RunOutcome::Failed {
                code: "HASH_MISMATCH".into()
            }
        )]
    );
    assert!(
        names(&dir).is_empty(),
        "nothing was delivered, no partial file"
    );
    assert_eq!(w.cat.object(obj).verification, Verification::Failed);
    assert!(w.conflicts().contains(&ConflictKind::RemoteHashMismatch));
    // The copy is no longer offered for download.
    assert_eq!(
        w.engine
            .enqueue_download(&w.env(), obj, dir.join("y.bin"), 0),
        Err(EngineError::Invalid("the copy is not available"))
    );
}

// ------------------------------------------------------------------ EN-5: verify jobs

#[test]
fn en5_a_verify_job_reports_damage_and_loss_and_deletes_nothing() {
    let w = fake_world();
    w.upload("a.bin", &data(3000, 6), 0);
    w.drive(1);
    let o = w.objects()[0].clone();
    let loc = o.locator.clone().unwrap();

    // Healthy.
    let ok = w
        .engine
        .enqueue_verify(&w.env(), o.storage_object_id, 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(w.drive(1), vec![(ok, RunOutcome::Completed)]);

    // One flipped byte: the size still matches, the hash does not.
    w.fake.corrupt_object(&loc);
    let bad = w
        .engine
        .enqueue_verify(&w.env(), o.storage_object_id, 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            bad,
            RunOutcome::Failed {
                code: "HASH_MISMATCH".into()
            }
        )]
    );
    assert_eq!(
        w.cat.object(o.storage_object_id).verification,
        Verification::Failed
    );
    assert_eq!(w.fake.object_count(), 1, "nothing was deleted");

    // Gone from the provider.
    w.fake.forget_object(&loc);
    let gone = w
        .engine
        .enqueue_verify(&w.env(), o.storage_object_id, 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            gone,
            RunOutcome::Failed {
                code: "OBJECT_MISSING".into()
            }
        )]
    );
    assert_eq!(
        w.cat.object(o.storage_object_id).state,
        ObjectState::Missing
    );
    let c = w.conflicts();
    assert!(
        c.contains(&ConflictKind::RemoteHashMismatch) && c.contains(&ConflictKind::RemoteMissing)
    );
    // A missing copy cannot be queued for verification again.
    assert!(w
        .engine
        .enqueue_verify(&w.env(), o.storage_object_id, 0)
        .is_err());
}

// ------------------------------------------------------------------ EN-6, EN-7: retries and limits

#[test]
fn en6_retries_back_off_exhaust_and_survive_clock_jumps() {
    let w = world_with(false, |c| c.max_attempts = 4);
    let job = w.upload("a.bin", &data(100, 1), 0);
    for _ in 0..2 {
        w.fake
            .push_fault(FakeFault::FailNextPut(ProviderError::Retryable(
                "net".into(),
            )));
    }
    let out = w.round(1);
    let RunOutcome::Retry { at } = out[0].1 else {
        panic!("{out:?}")
    };
    assert!(
        (T0 + 4_000..=T0 + 6_000).contains(&at),
        "5 s +/- 20 percent, got {}",
        at - T0
    );
    let j = w.job(job);
    assert_eq!(
        (j.attempt, j.failure, j.exec, j.phase),
        (1, FailureClass::Retryable, Exec::Runnable, Phase::Queued)
    );
    assert_eq!(
        j.remote_outcome,
        RemoteOutcome::NotStarted,
        "a definite error clears the in-flight mark"
    );
    assert!(w.round(1).is_empty(), "not due yet: no retry storm");

    // Due: the second attempt fails, with a longer delay.
    w.clock.set(at);
    let out = w.round(1);
    let RunOutcome::Retry { at: at2 } = out[0].1 else {
        panic!("{out:?}")
    };
    assert!((at2 - at) >= 8_000, "doubled: {}", at2 - at);

    // The clock is set back by ten days: the waiting job is due at once, not after ten days.
    w.clock.set(T0 - 10 * 24 * 3_600_000);
    assert_eq!(w.drive(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(w.job(job).attempt, 3);
    assert_eq!(
        w.fake.object_count(),
        1,
        "one object, the same intent reused"
    );
}

#[test]
fn en6b_attempts_run_out_exactly_once_and_the_job_fails_with_exhausted() {
    let w = world_with(false, |c| c.max_attempts = 3);
    let job = w.upload("a.bin", &data(100, 1), 0);
    for _ in 0..5 {
        w.fake
            .push_fault(FakeFault::FailNextPut(ProviderError::Io("disk".into())));
    }
    let mut last = None;
    for _ in 0..10 {
        w.clock.advance(3_600_000); // always due
        let out = w.round(1);
        if out.is_empty() {
            break;
        }
        last = Some(out[0].1.clone());
    }
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.failure, j.attempt),
        (Lifecycle::Failed, FailureClass::Exhausted, 3),
        "G-6"
    );
    assert_eq!(last, Some(RunOutcome::Failed { code: "IO".into() }));
    assert_eq!(
        w.fake.calls().iter().filter(|c| **c == "put").count(),
        3,
        "no attempt beyond the limit"
    );
    assert!(
        w.objects().iter().all(|o| o.state == ObjectState::Deleted),
        "the abandoned intent is not left pending"
    );
    // A forward jump of the clock only makes a retry earlier.
    let w2 = fake_world();
    let job2 = w2.upload("a.bin", &data(100, 1), 0);
    w2.fake
        .push_fault(FakeFault::FailNextPut(ProviderError::Retryable("x".into())));
    w2.round(1);
    w2.clock.advance(10 * 24 * 3_600_000);
    assert_eq!(w2.drive(1), vec![(job2, RunOutcome::Completed)]);
}

#[test]
fn en7_a_rate_limit_waits_at_least_as_long_and_lowers_concurrency_until_it_recovers() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    assert_eq!(w.engine.provider_cap(w.cat.provider), 2);
    w.fake
        .push_fault(FakeFault::FailNextPut(ProviderError::RateLimited {
            wait_ms: 120_000,
        }));
    let out = w.round(1);
    let RunOutcome::Retry { at } = out[0].1 else {
        panic!("{out:?}")
    };
    assert!(at >= T0 + 120_000, "waits at least what the provider asked");
    assert_eq!(w.job(job).failure, FailureClass::RateLimited);
    assert_eq!(
        w.engine.provider_cap(w.cat.provider),
        1,
        "concurrency halves"
    );
    w.clock.set(at - 1);
    assert!(w.round(1).is_empty(), "still waiting");
    w.clock.set(at);
    assert_eq!(w.drive(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(
        w.engine.provider_cap(w.cat.provider),
        2,
        "back to normal after a success"
    );
}

// ------------------------------------------------------------------ EN-8: cancellation

#[test]
fn en8_cancel_before_start_makes_no_provider_call() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    let j = w.engine.cancel_job(&w.env(), job).unwrap();
    assert_eq!(j.lifecycle, Lifecycle::Cancelled);
    assert!(w.drive(1).is_empty());
    assert!(w.fake.calls().is_empty());
    assert!(w.objects().is_empty());
}

/// Polls `fut` once so it runs up to the provider's gate.
fn start<F: std::future::Future + Unpin>(fut: &mut F) {
    let waker = CountingWaker::new();
    assert!(
        poll_once(fut, &waker).is_pending(),
        "the worker should be waiting at the gate"
    );
}

#[test]
fn en8_cancel_mid_transfer_reconciles_and_leaves_nothing_behind() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    let gate = Gate::new();
    w.fake.set_put_gate(gate.clone());
    let env = w.env();
    let mut fut = Box::pin(w.engine.run_job(&env, job, ctx()));
    start(&mut fut);
    assert_eq!(w.job(job).exec, Exec::Running);
    assert_eq!(
        w.job(job).remote_outcome,
        RemoteOutcome::InFlight,
        "the intent was written before the call"
    );

    let j = w.engine.cancel_job(&env, job).unwrap();
    assert_eq!(
        (j.exec, j.reconciliation),
        (Exec::Cancelling, Reconciliation::Required),
        "G-5"
    );
    gate.open();
    assert_eq!(block_on(fut).unwrap(), RunOutcome::Cancelled);
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.reconciliation, j.remote_outcome),
        (
            Lifecycle::Cancelled,
            Reconciliation::Done,
            RemoteOutcome::ConfirmedAbsent
        )
    );
    assert_eq!(w.fake.object_count(), 0, "nothing was stored");
    assert!(
        w.objects().iter().all(|o| o.state == ObjectState::Deleted),
        "the intent is closed"
    );
}

/// Blocks a worker at a named failpoint until the test lets it go.
struct Rendezvous {
    point: &'static str,
    reached: Arc<(Mutex<bool>, Condvar)>,
    release: Arc<(Mutex<bool>, Condvar)>,
}
impl Failpoints for Rendezvous {
    fn hit(&self, name: &'static str) -> Result<(), Crash> {
        if name == self.point {
            *self.reached.0.lock().unwrap() = true;
            self.reached.1.notify_all();
            let mut g = self.release.0.lock().unwrap();
            let start = std::time::Instant::now();
            while !*g && start.elapsed() < std::time::Duration::from_secs(30) {
                g = self
                    .release
                    .1
                    .wait_timeout(g, std::time::Duration::from_millis(20))
                    .unwrap()
                    .0;
            }
        }
        Ok(())
    }
}

fn wait_for(flag: &(Mutex<bool>, Condvar)) {
    let start = std::time::Instant::now();
    let mut g = flag.0.lock().unwrap();
    while !*g {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(30),
            "the worker never arrived"
        );
        g = flag
            .1
            .wait_timeout(g, std::time::Duration::from_millis(20))
            .unwrap()
            .0;
    }
}

#[test]
fn en8_cancel_after_the_commit_point_keeps_the_stored_copy_and_flags_it() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(2000, 2), 0);
    let (reached, release) = (
        Arc::new((Mutex::new(false), Condvar::new())),
        Arc::new((Mutex::new(false), Condvar::new())),
    );
    let fp = Arc::new(Rendezvous {
        point: "eng.upload.after_provider",
        reached: reached.clone(),
        release: release.clone(),
    });
    let outcome = std::thread::scope(|s| {
        let worker =
            s.spawn(|| block_on(w.engine.run_job(&w.env(), job, ctx().with_failpoints(fp))));
        wait_for(&reached); // the provider has stored the object; the result is not recorded yet
        w.engine.cancel_job(&w.env(), job).unwrap();
        *release.0.lock().unwrap() = true;
        release.1.notify_all();
        worker.join().unwrap()
    });
    assert_eq!(outcome.unwrap(), RunOutcome::Cancelled);
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.remote_outcome),
        (Lifecycle::Cancelled, RemoteOutcome::ConfirmedPresent)
    );
    assert_eq!(
        w.fake.object_count(),
        1,
        "CN-4: the committed object is not deleted"
    );
    let o = &w.objects()[0];
    assert_eq!(
        (o.state, o.verification),
        (ObjectState::Present, Verification::VerifiedHash),
        "recorded, and verified by the read-back"
    );
    assert!(
        w.conflicts().contains(&ConflictKind::OrphanRemote),
        "flagged for the user, never deleted"
    );
}

// ------------------------------------------------------------------ EN-9: pause, suspend, auth

#[test]
fn en9_pausing_a_running_upload_stops_it_and_resuming_reconciles_then_restarts() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    let gate = Gate::new();
    w.fake.set_put_gate(gate.clone());
    let env = w.env();
    let mut fut = Box::pin(w.engine.run_job(&env, job, ctx()));
    start(&mut fut);
    let j = w.engine.pause_job(&env, job).unwrap();
    assert_eq!(
        (j.exec, j.attempt, j.reconciliation),
        (Exec::Paused, 0, Reconciliation::Required),
        "not a failed attempt"
    );
    gate.open();
    assert_eq!(block_on(fut).unwrap(), RunOutcome::Paused);
    assert!(
        w.drive(1).is_empty(),
        "a paused job is never started by the scheduler"
    );

    // The old gate is open for good. Resuming must first reconcile, then upload again (E-6).
    w.engine.resume_job(&env, job).unwrap();
    let out = w.drive(1);
    assert_eq!(
        out,
        vec![(job, RunOutcome::Reconciled), (job, RunOutcome::Completed)],
        "{out:?}"
    );
    assert_eq!(w.fake.object_count(), 1, "one object, no duplicate");
    assert_eq!(
        w.fake
            .calls()
            .iter()
            .filter(|c| **c == "find_by_marker")
            .count(),
        1,
        "reconcile before retry (G-1)"
    );
}

#[test]
fn en9_platform_restrictions_suspend_and_resume_but_never_override_a_user_pause() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    w.platform.set_reasons(SuspendReason::NetworkLost.bit());
    assert!(
        w.drive(1).is_empty(),
        "nothing starts while the network is lost"
    );
    let j = w.job(job);
    assert_eq!(
        (j.exec, j.suspend_reasons),
        (Exec::Suspended, SuspendReason::NetworkLost.bit())
    );
    w.platform.set_reasons(0);
    assert_eq!(
        w.drive(1),
        vec![(job, RunOutcome::Completed)],
        "released when the restriction ends"
    );

    let job2 = w.upload("b.bin", &data(100, 2), 0);
    w.engine.pause_job(&w.env(), job2).unwrap();
    w.platform.set_reasons(SuspendReason::AppBackgrounded.bit());
    assert!(w.drive(1).is_empty());
    w.platform.set_reasons(0);
    assert!(w.drive(1).is_empty());
    assert_eq!(
        w.job(job2).exec,
        Exec::Paused,
        "G-7: only the user releases a pause"
    );
    w.engine.resume_job(&w.env(), job2).unwrap();
    assert_eq!(w.drive(1), vec![(job2, RunOutcome::Completed)]);
}

#[test]
fn en9_a_provider_that_needs_sign_in_suspends_its_jobs_without_failing_them() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    w.fake
        .push_fault(FakeFault::FailNextPut(ProviderError::AuthRequired));
    assert_eq!(w.round(1), vec![(job, RunOutcome::Suspended)]);
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.exec, j.suspend_reasons),
        (
            Lifecycle::Active,
            Exec::Suspended,
            SuspendReason::AuthRequired.bit()
        )
    );
    assert_eq!(j.attempt, 0, "a suspension is not a failed attempt");
    assert!(
        w.objects().iter().all(|o| o.state == ObjectState::Pending),
        "nothing is marked present or verified"
    );
    assert!(w.drive(1).is_empty());
    // Signing in again releases the jobs. The platform policy does not touch this reason.
    w.platform.set_reasons(0);
    w.engine.apply_platform_policy(&w.env()).unwrap();
    assert_eq!(w.job(job).exec, Exec::Suspended);
    assert_eq!(
        w.engine
            .resume_all(&w.env(), SuspendReason::AuthRequired)
            .unwrap(),
        1
    );
    assert_eq!(w.drive(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(w.fake.object_count(), 1);
}

// ------------------------------------------------------------------ EN-10: limits and priority

#[test]
fn en10_priority_and_the_per_provider_limit_decide_what_starts() {
    let w = world_with(false, |c| {
        c.max_running = 3;
        c.max_running_per_provider = 2;
    });
    let ids: Vec<JobId> = [0, 5, 5, 9, 1]
        .iter()
        .enumerate()
        .map(|(i, p)| w.upload(&format!("f{i}.bin"), &data(50, i as u8), *p))
        .collect();
    let plan = w.engine.plan(&w.env()).unwrap();
    // Highest priority first, then the older of the two with priority 5. Two for one provider.
    assert_eq!(plan.run, vec![ids[3], ids[1]]);
    assert!(plan.settle.is_empty() && plan.exhausted.is_empty());

    // Two jobs are running (held at the gate): nothing more may start for that provider.
    let gate = Gate::new();
    w.fake.set_put_gate(gate.clone());
    let env = w.env();
    let mut f1 = Box::pin(w.engine.run_job(&env, ids[3], ctx()));
    let mut f2 = Box::pin(w.engine.run_job(&env, ids[1], ctx()));
    start(&mut f1);
    start(&mut f2);
    assert!(
        w.engine.plan(&env).unwrap().run.is_empty(),
        "the provider is at its limit"
    );
    gate.open();
    assert_eq!(block_on(f1).unwrap(), RunOutcome::Completed);
    assert_eq!(block_on(f2).unwrap(), RunOutcome::Completed);
    assert_eq!(
        w.engine.plan(&env).unwrap().run,
        vec![ids[2], ids[4]],
        "the next two by priority, then age"
    );
}

// ------------------------------------------------------------------ EN-11: disk full

#[test]
fn en11_a_full_destination_is_retryable_and_leaves_the_catalog_and_folders_clean() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    w.fake
        .push_fault(FakeFault::FailNextPut(ProviderError::InsufficientSpace {
            needed: None,
            available: None,
        }));
    let out = w.round(1);
    assert!(matches!(out[0].1, RunOutcome::Retry { .. }));
    let j = w.job(job);
    assert_eq!(
        (j.error_code.as_deref(), j.failure),
        (Some("INSUFFICIENT_SPACE"), FailureClass::Retryable)
    );
    assert!(
        w.objects().iter().all(|o| o.state == ObjectState::Pending),
        "only the recorded intent"
    );
    // A full download folder: no partial file, a retry later.
    w.clock.advance(3_600_000);
    w.drive(1);
    let obj = w.objects()[0].storage_object_id;
    let dir = w.work.path().join("out");
    std::fs::create_dir(&dir).unwrap();
    let dl = w
        .engine
        .enqueue_download(&w.env(), obj, dir.join("x.bin"), 0)
        .unwrap()
        .job()
        .job_id;
    w.fake
        .push_fault(FakeFault::FailNextGet(ProviderError::InsufficientSpace {
            needed: None,
            available: None,
        }));
    let out = w.round(1);
    assert!(matches!(out[0].1, RunOutcome::Retry { .. }), "{out:?}");
    assert!(names(&dir).is_empty());
    w.clock.advance(3_600_000);
    assert_eq!(w.drive(1), vec![(dl, RunOutcome::Completed)]);
    assert_eq!(names(&dir), ["x.bin"]);
}

// ------------------------------------------------------------------ EN-12, EN-13: progress and transactions

/// Wraps a provider to check that no call happens inside a transaction (EN-13) and to flood the
/// progress sink with out-of-order reports (EN-12).
struct Spy {
    inner: Arc<FakeProvider>,
    in_tx: Arc<AtomicBool>,
    spam: bool,
    calls: AtomicUsize,
}
impl Spy {
    fn check(&self) {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert!(
            !self.in_tx.load(Ordering::SeqCst),
            "INV-12: a provider call happened inside a transaction"
        );
    }
}
struct SpyFiles(Arc<dyn LocalFiles>, Arc<AtomicBool>, AtomicUsize);
impl LocalFiles for SpyFiles {
    fn hash_file(&self, path: PathBuf, ctx: OpContext) -> BoxFuture<'_, PResult<FileDigest>> {
        assert!(
            !self.1.load(Ordering::SeqCst),
            "a file call inside a transaction"
        );
        self.0.hash_file(path, ctx)
    }
    fn file_len(&self, p: &std::path::Path) -> PResult<u64> {
        assert!(!self.1.load(Ordering::SeqCst));
        self.0.file_len(p)
    }
    fn publish_no_replace(&self, a: &std::path::Path, b: &std::path::Path) -> PResult<()> {
        assert!(!self.1.load(Ordering::SeqCst));
        self.2.fetch_add(1, Ordering::SeqCst);
        self.0.publish_no_replace(a, b)
    }
    fn remove_file(&self, p: &std::path::Path) -> PResult<()> {
        assert!(!self.1.load(Ordering::SeqCst));
        self.0.remove_file(p)
    }
}
struct WatchedStore<'a> {
    inner: &'a dyn Store,
    in_tx: Arc<AtomicBool>,
    writes: AtomicUsize,
}
impl Store for WatchedStore<'_> {
    fn read(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.in_tx.store(true, Ordering::SeqCst);
        let r = self.inner.read(f);
        self.in_tx.store(false, Ordering::SeqCst);
        r
    }
    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.in_tx.store(true, Ordering::SeqCst);
        let r = self.inner.write(f);
        self.in_tx.store(false, Ordering::SeqCst);
        r
    }
}
macro_rules! delegate {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {
        $(fn $name(&self, $($arg: $ty),*) -> BoxFuture<'_, PResult<$ret>> { self.check(); self.inner.$name($($arg),*) })*
    };
}
impl StorageProvider for Spy {
    fn descriptor(&self) -> ProviderDescriptor {
        self.inner.descriptor()
    }
    fn validate_locator(&self, l: &pcs_domain::storage::ProviderLocator) -> PResult<()> {
        self.inner.validate_locator(l)
    }
    fn put(&self, req: PutRequest, ctx: OpContext) -> BoxFuture<'_, PResult<PutOutcome>> {
        self.check();
        if self.spam {
            if let Some(p) = &ctx.progress {
                for i in 0..50_000u64 {
                    // Interleave large and small values: the recorded progress may never go down.
                    p.report(if i % 2 == 0 { i } else { i / 2 }, req.expected_size);
                }
            }
        }
        self.inner.put(req, ctx)
    }
    delegate! {
        capabilities() -> ProviderCapabilities;
        list_objects(req: ListRequest, ctx: OpContext) -> ProviderPage;
        object_metadata(l: pcs_domain::storage::ProviderLocator, ctx: OpContext) -> ProviderObjectMetadata;
        find_by_marker(m: String, ctx: OpContext) -> Vec<ProviderObjectMetadata>;
        get(req: GetRequest, ctx: OpContext) -> GetOutcome;
        verify(l: pcs_domain::storage::ProviderLocator, v: VerifyLevel, ctx: OpContext) -> VerificationReport;
        trash(l: pcs_domain::storage::ProviderLocator, ctx: OpContext) -> TrashOutcome;
        restore(req: RestoreRequest, ctx: OpContext) -> RestoreOutcome;
        list_trash(ctx: OpContext) -> Vec<TrashItem>;
        purge(c: PurgeConfirmation, ctx: OpContext) -> PurgeOutcome;
    }
}

#[test]
fn en12_en13_progress_is_monotonic_writes_are_bounded_and_no_call_runs_inside_a_transaction() {
    let w = fake_world();
    let in_tx = Arc::new(AtomicBool::new(false));
    let spy = Arc::new(Spy {
        inner: w.fake.clone(),
        in_tx: in_tx.clone(),
        spam: true,
        calls: AtomicUsize::new(0),
    });
    w.registry.add(w.cat.provider, spy.clone());
    let store = WatchedStore {
        inner: &w.cat.store,
        in_tx: in_tx.clone(),
        writes: AtomicUsize::new(0),
    };
    let spy_files = SpyFiles(w.files.clone(), in_tx.clone(), AtomicUsize::new(0));
    let env = EngineEnv {
        store: &store,
        files: &spy_files,
        ..w.env()
    };

    let bytes = data(60_000, 1);
    let (asset, src) = w.asset("a.bin", &bytes);
    let job = w
        .engine
        .enqueue_upload(&env, asset, w.cat.provider, src, 0)
        .unwrap()
        .job()
        .job_id;
    let writes_before = store.writes.load(Ordering::SeqCst);
    assert_eq!(
        block_on(w.engine.run_job(&env, job, ctx())).unwrap(),
        RunOutcome::Completed
    );
    let writes = store.writes.load(Ordering::SeqCst) - writes_before;
    // 50,000 progress reports caused no writes of their own: only the step boundaries wrote.
    assert!(writes <= 8, "{writes} transactions for one upload");
    let j = w.job(job);
    assert_eq!(
        j.progress_bytes, j.total_bytes,
        "progress ends at the total"
    );
    assert!(
        w.engine.live_progress(job).is_none(),
        "no live entry after the job ended"
    );

    // Download and verify run through the same checks.
    let obj = w.objects()[0].storage_object_id;
    let dir = w.work.path().join("o");
    std::fs::create_dir(&dir).unwrap();
    let dl = w
        .engine
        .enqueue_download(&env, obj, dir.join("x"), 0)
        .unwrap()
        .job()
        .job_id;
    let vf = w.engine.enqueue_verify(&env, obj, 0).unwrap().job().job_id;
    assert_eq!(
        block_on(w.engine.run_job(&env, dl, ctx())).unwrap(),
        RunOutcome::Completed
    );
    assert_eq!(
        block_on(w.engine.run_job(&env, vf, ctx())).unwrap(),
        RunOutcome::Completed
    );
    assert!(
        spy.calls.load(Ordering::SeqCst) >= 5,
        "the calls went through the wrapper"
    );
    assert!(spy_files.2.load(Ordering::SeqCst) >= 1);
    assert_eq!(std::fs::read(dir.join("x")).unwrap(), bytes);
}

// ------------------------------------------------------------------ EN-14, EN-15: locks and concurrency

#[test]
fn en14_a_busy_object_leaves_the_job_untouched_and_other_objects_proceed() {
    let w = fake_world();
    w.upload("a.bin", &data(100, 1), 0);
    w.drive(1);
    let obj = w.objects()[0].storage_object_id;
    let dir = w.work.path().join("out");
    std::fs::create_dir(&dir).unwrap();
    let dl = w
        .engine
        .enqueue_download(&w.env(), obj, dir.join("x"), 0)
        .unwrap()
        .job()
        .job_id;
    let other = w.upload("b.bin", &data(100, 2), 0);

    // Another operation (for example a trash) holds the object.
    let held = w.engine.locks.try_lock(obj.as_bytes()).unwrap();
    let before = w.job(dl);
    assert_eq!(w.run(dl), RunOutcome::NotRunnable);
    assert_eq!(w.job(dl), before, "the job is exactly as it was");
    assert_eq!(
        w.run(other),
        RunOutcome::Completed,
        "a different object is not blocked"
    );
    drop(held);
    assert_eq!(w.run(dl), RunOutcome::Completed);
    assert!(!w.engine.locks.is_locked(obj.as_bytes()));
}

#[test]
fn en15_many_uploads_complete_concurrently_with_no_runtime_and_no_ui() {
    let w = world_with(true, |c| {
        c.max_running = 4;
        c.max_running_per_provider = 4;
    });
    let ids: Vec<JobId> = (0..10u8)
        .map(|i| w.upload(&format!("f{i}.bin"), &data(200_000 + usize::from(i), i), 0))
        .collect();
    let out = w.drive(4);
    assert_eq!(out.len(), ids.len(), "every job ran once: {out:?}");
    assert!(out.iter().all(|(_, o)| *o == RunOutcome::Completed));
    let objs = w.objects();
    assert_eq!(objs.len(), 10);
    assert!(objs
        .iter()
        .all(|o| o.state == ObjectState::Present && o.verification == Verification::VerifiedHash));
    let markers: std::collections::HashSet<_> =
        objs.iter().map(|o| o.intent_marker.clone()).collect();
    assert_eq!(markers.len(), 10, "one marker per upload");
    assert_eq!(
        w.cat
            .snapshot()
            .assets
            .iter()
            .filter(|a| a.status == AssetStatus::Active)
            .count(),
        10
    );
}

// ------------------------------------------------------------------ reconcile basics (RR in M3.4 goes further)

#[test]
fn an_unknown_outcome_is_reconciled_before_anything_is_retried() {
    // The provider stored the object but could not say so.
    let w = fake_world();
    let job = w.upload("a.bin", &data(500, 1), 0);
    w.fake.push_fault(FakeFault::NextPutUnknownButStored);
    assert_eq!(w.round(1), vec![(job, RunOutcome::AwaitingReconciliation)]);
    let j = w.job(job);
    assert_eq!(
        (j.exec, j.reconciliation, j.remote_outcome),
        (
            Exec::Runnable,
            Reconciliation::Required,
            RemoteOutcome::InFlight
        )
    );
    let plan = w.engine.plan(&w.env()).unwrap();
    assert!(
        plan.run.is_empty() && plan.settle == vec![job],
        "it is settled, never started again"
    );
    assert_eq!(
        w.round(1),
        vec![(job, RunOutcome::Completed)],
        "found by its marker, adopted and verified"
    );
    assert_eq!(
        w.fake.calls().iter().filter(|c| **c == "put").count(),
        1,
        "no second upload (G-1)"
    );
    assert_eq!((w.fake.object_count(), w.objects().len()), (1, 1));
    assert_eq!(w.objects()[0].verification, Verification::VerifiedHash);

    // The provider did not store it: after reconciliation the retry reuses the same marker.
    let w = fake_world();
    let job = w.upload("a.bin", &data(500, 1), 0);
    w.fake.push_fault(FakeFault::NextPutUnknownNotStored);
    assert_eq!(w.round(1), vec![(job, RunOutcome::AwaitingReconciliation)]);
    let marker = w.objects()[0].intent_marker.clone();
    assert_eq!(w.round(1), vec![(job, RunOutcome::Reconciled)]);
    assert_eq!(w.job(job).remote_outcome, RemoteOutcome::ConfirmedAbsent);
    assert_eq!(w.round(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(w.objects().len(), 1);
    assert_eq!(w.objects()[0].intent_marker, marker);
    assert_eq!(w.fake.calls().iter().filter(|c| **c == "put").count(), 2);
}

#[test]
fn diagnostics_carry_ids_and_codes_only() {
    let w = fake_world();
    w.upload("secret-name.bin", &data(100, 1), 0);
    w.drive(1);
    let events = w.diag.events();
    assert!(!events.is_empty());
    let text = format!("{events:?}");
    assert!(
        !text.contains("secret-name") && !text.contains("src"),
        "no names or paths: {text}"
    );
    assert!(events.iter().all(|e| e.name == "job.transition"));
}
