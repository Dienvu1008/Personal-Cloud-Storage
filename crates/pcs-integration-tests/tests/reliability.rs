//! Reliability of the transfer engine (M3.4): crashes at every step, startup recovery, leases,
//! reconciliation, a seeded model test and the database-level guards. A crash is simulated by a
//! failpoint that makes `run_job` return `EngineError::Crash`; "restart" replaces the engine with a
//! new instance over the same database, providers and folders, exactly what a new process sees.
mod common;

use common::eng::*;
use pcs_application::transfer::*;
use pcs_domain::enums::*;
use pcs_domain::transfer::TransferJob;
use pcs_domain::{JobId, StorageObjectId};
use pcs_ports::*;
use pcs_testkit::*;
use std::sync::Arc;

fn crash_ctx(point: &'static str) -> OpContext {
    ctx().with_failpoints(Arc::new(ScriptedFailpoints::crash_at(&[point])))
}

/// Runs one job until the failpoint "kills the process".
fn crash_at(w: &W, job: JobId, point: &'static str) {
    let r = block_on(w.engine.run_job(&w.env(), job, crash_ctx(point)));
    assert_eq!(
        r,
        Err(EngineError::Crash(point)),
        "the failpoint was reached"
    );
}

fn recover_startup(w: &mut W, instance: &str) -> RecoveryReport {
    w.restart(instance);
    block_on(w.engine.recover(&w.env(), RecoveryMode::Startup, ctx())).unwrap()
}

fn copies(w: &W, marker: &str) -> usize {
    let p = w.registry.provider(w.cat.provider).unwrap();
    block_on(p.find_by_marker(marker.to_string(), ctx()))
        .unwrap()
        .len()
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn start<F: std::future::Future + Unpin>(fut: &mut F) {
    let waker = CountingWaker::new();
    assert!(
        poll_once(fut, &waker).is_pending(),
        "the worker should be at the gate"
    );
}

const UPLOAD_POINTS: [&str; 4] = [
    "eng.upload.after_preflight",
    "eng.upload.after_intent",
    "eng.upload.after_provider",
    "eng.upload.after_result",
];

// ------------------------------------------------------------------ RR-1: the kill matrix

#[test]
fn rr1_a_crash_at_every_upload_step_ends_with_one_verified_copy_and_no_orphan() {
    for point in UPLOAD_POINTS {
        let mut w = disk_world();
        let bytes = data(600_000, 3);
        let job = w.upload("a.bin", &bytes, 0);
        let src = w.work.path().join("src/a.bin");
        crash_at(&w, job, point);
        let before = w.job(job);
        assert_eq!(
            before.exec,
            Exec::Running,
            "{point}: the dead worker still holds the job"
        );

        let report = recover_startup(&mut w, "engine-2");
        let in_flight = matches!(
            point,
            "eng.upload.after_intent" | "eng.upload.after_provider"
        );
        assert_eq!(report.jobs_recovered, 1, "{point}");
        assert_eq!(report.reconcile_required, usize::from(in_flight), "{point}");
        let mid = w.job(job);
        assert_eq!(
            (mid.exec, mid.phase, mid.lease.is_none()),
            (Exec::Runnable, Phase::Queued, true)
        );
        assert_eq!(
            mid.reconciliation == Reconciliation::Required,
            in_flight,
            "{point}"
        );
        assert!(
            mid.updated_at <= w.clock.now_ms(),
            "stored times stay on the real clock"
        );

        let out = w.drive(1);
        assert!(
            matches!(out.last(), Some((j, RunOutcome::Completed)) if *j == job),
            "{point}: {out:?}"
        );
        let objs = w.objects();
        assert_eq!(objs.len(), 1, "{point}: no duplicate object");
        let o = &objs[0];
        assert_eq!(
            (o.state, o.verification),
            (ObjectState::Present, Verification::VerifiedHash)
        );
        assert_eq!(
            copies(&w, &o.intent_marker),
            1,
            "{point}: exactly one stored copy"
        );
        assert!(w.conflicts().is_empty(), "{point}: no orphan, no conflict");
        assert_eq!(w.read_back(o.storage_object_id, "rb.tmp"), bytes, "{point}");
        assert_eq!(
            std::fs::read(&src).unwrap(),
            bytes,
            "{point}: the original is untouched"
        );
        let events = w.events(job);
        assert!(
            events.contains(&"RecoverStaleLease".to_string()),
            "{point}: {events:?}"
        );
        assert_eq!(
            events.contains(&"ReconcileFound".to_string()),
            point == "eng.upload.after_provider",
            "{point}: an object that was stored is adopted, never uploaded twice"
        );
    }
}

// ------------------------------------------------------------------ RR-2: unknown outcomes

#[test]
fn rr2_an_unknown_outcome_is_reconciled_before_put_runs_again() {
    let order = |w: &W| -> Vec<&'static str> {
        w.fake
            .calls()
            .into_iter()
            .filter(|c| matches!(*c, "put" | "find_by_marker"))
            .collect()
    };
    // Stored but unreported, and the process restarts before the reconciliation ran.
    let mut w = fake_world();
    let job = w.upload("a.bin", &data(900, 1), 0);
    w.fake.push_fault(FakeFault::NextPutUnknownButStored);
    assert_eq!(w.round(1), vec![(job, RunOutcome::AwaitingReconciliation)]);
    let report = recover_startup(&mut w, "engine-2");
    assert_eq!(
        report.jobs_recovered, 0,
        "no worker was lost, the job already waits"
    );
    assert_eq!(w.job(job).reconciliation, Reconciliation::Required);
    assert_eq!(w.round(1), vec![(job, RunOutcome::Completed)]);
    assert_eq!(order(&w), ["put", "find_by_marker"], "no second put");
    assert_eq!((w.fake.object_count(), w.objects().len()), (1, 1));

    // Not stored: reconcile first, then the retry reuses the marker.
    let mut w = fake_world();
    let job = w.upload("a.bin", &data(900, 1), 0);
    w.fake.push_fault(FakeFault::NextPutUnknownNotStored);
    assert_eq!(w.round(1), vec![(job, RunOutcome::AwaitingReconciliation)]);
    let marker = w.objects()[0].intent_marker.clone();
    recover_startup(&mut w, "engine-2");
    w.drive(1);
    assert_eq!(order(&w), ["put", "find_by_marker", "put"]);
    assert_eq!(w.job(job).lifecycle, Lifecycle::Completed);
    assert_eq!(w.objects().len(), 1);
    assert_eq!(w.objects()[0].intent_marker, marker);
    assert_eq!(copies(&w, &marker), 1);
}

// ------------------------------------------------------------------ RR-3: duplicate marker

#[test]
fn rr3_two_objects_with_one_marker_open_a_conflict_and_nothing_is_deleted() {
    let w = fake_world();
    let (asset, src) = w.asset("a.bin", &data(700, 5));
    let job = w
        .engine
        .enqueue_upload(&w.env(), asset, w.cat.provider, src.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    w.fake.push_fault(FakeFault::NextPutUnknownButStored);
    assert_eq!(w.round(1), vec![(job, RunOutcome::AwaitingReconciliation)]);
    let obj = w.objects()[0].clone();
    // A second object appears under the same marker (for example a crashed earlier attempt).
    let p = w.registry.provider(w.cat.provider).unwrap();
    let again = block_on(p.put(
        PutRequest {
            object_id: StorageObjectId::from_bytes([9; 16]),
            source_path: src,
            expected_size: obj.size_bytes,
            marker: obj.intent_marker.clone(),
            hints: None,
            resume: None,
        },
        ctx(),
    ))
    .unwrap();
    assert!(matches!(again, PutOutcome::Stored { .. }));
    assert_eq!(copies(&w, &obj.intent_marker), 2);

    w.round(1);
    assert!(w.conflicts().contains(&ConflictKind::RemoteDuplicate));
    let j = w.job(job);
    assert_eq!(j.lifecycle, Lifecycle::Failed, "{j:?}");
    assert_ne!(j.remote_outcome, RemoteOutcome::InFlight, "G-4");
    assert_eq!(w.objects()[0].state, ObjectState::Unknown);
    assert_eq!(w.fake.object_count(), 2, "nothing was deleted");
    assert!(w.drive(1).is_empty(), "the job is not retried");
}

// ------------------------------------------------------------------ RR-4: the recovery table

#[test]
fn rr4_every_row_of_the_startup_recovery_table() {
    // Upload, NOT_STARTED, IN_FLIGHT and CONFIRMED_PRESENT-not-verified are RR-1. Here the
    // remaining rows, and the shape of the recovered state of the ConfirmedPresent row.
    let mut w = disk_world();
    let bytes = data(50_000, 2);
    let job = w.upload("a.bin", &bytes, 0);
    crash_at(&w, job, "eng.upload.after_result");
    let c = w.job(job);
    assert_eq!(
        (c.phase, c.remote_outcome),
        (Phase::Verifying, RemoteOutcome::ConfirmedPresent)
    );
    recover_startup(&mut w, "engine-2");
    let r = w.job(job);
    assert_eq!(
        (r.exec, r.phase, r.remote_outcome, r.reconciliation),
        (
            Exec::Runnable,
            Phase::Queued,
            RemoteOutcome::ConfirmedPresent,
            Reconciliation::None
        )
    );
    assert_eq!(w.run(job), RunOutcome::Completed);
    assert!(
        w.events(job).contains(&"SkipToVerify".to_string()),
        "only the read-back is left"
    );
    assert_eq!(w.objects().len(), 1);
    let obj = w.objects()[0].storage_object_id;

    // Download: Running at the crash. Recovery makes it runnable and removes the partial file.
    let out = w.work.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let target = out.join("copy.bin");
    let dl = w
        .engine
        .enqueue_download(&w.env(), obj, target.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    crash_at(&w, dl, "eng.download.after_provider");
    assert_eq!(
        names(&out),
        ["copy.bin.pcs-part"],
        "the temporary file is all that exists"
    );
    let report = recover_startup(&mut w, "engine-3");
    assert_eq!(
        (report.jobs_recovered, report.partial_files_removed),
        (1, 1)
    );
    assert!(names(&out).is_empty());
    let d = w.job(dl);
    assert_eq!((d.exec, d.phase), (Exec::Runnable, Phase::Queued));
    assert_eq!(w.drive(1), vec![(dl, RunOutcome::Completed)]);
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert_eq!(names(&out), ["copy.bin"]);

    // Verify: Running at the crash, runnable afterwards.
    let vf = w
        .engine
        .enqueue_verify(&w.env(), obj, 0)
        .unwrap()
        .job()
        .job_id;
    crash_at(&w, vf, "eng.verify.after_start");
    assert_eq!(w.job(vf).exec, Exec::Running);
    recover_startup(&mut w, "engine-4");
    assert_eq!(w.job(vf).exec, Exec::Runnable);
    assert_eq!(w.drive(1), vec![(vf, RunOutcome::Completed)]);

    // Paused and suspended jobs have no worker: recovery leaves them alone.
    let paused = w.upload("p.bin", &data(100, 9), 0);
    w.engine.pause_job(&w.env(), paused).unwrap();
    let report = recover_startup(&mut w, "engine-5");
    assert_eq!(report.jobs_recovered, 0);
    assert_eq!(w.job(paused).exec, Exec::Paused);
}

#[test]
fn rr4b_a_job_that_was_being_cancelled_and_reconciled_finishes_its_cancellation() {
    let mut w = fake_world();
    let job = w.upload("a.bin", &data(800, 1), 0);
    crash_at(&w, job, "eng.upload.after_provider");
    recover_startup(&mut w, "engine-2");
    // The user cancels while the upload outcome is still unknown, and the reconciliation that
    // follows also dies half way.
    let c = w.engine.cancel_job(&w.env(), job).unwrap();
    assert_eq!(
        (c.exec, c.reconciliation),
        (Exec::Cancelling, Reconciliation::Required)
    );
    crash_at(&w, job, "eng.reconcile.after_start");
    let stuck = w.job(job);
    assert_eq!(
        (stuck.exec, stuck.reconciliation),
        (Exec::Cancelling, Reconciliation::Running)
    );
    assert!(stuck.lease.is_some());

    let report = recover_startup(&mut w, "engine-3");
    assert_eq!(report.jobs_recovered, 1);
    let r = w.job(job);
    assert_eq!(
        (r.exec, r.reconciliation, r.lease.is_none()),
        (Exec::Cancelling, Reconciliation::Required, true),
        "still cancelling, and the reconciliation starts over"
    );
    let out = w.drive(1);
    assert!(
        matches!(out.last(), Some((_, RunOutcome::Cancelled))),
        "{out:?}"
    );
    let j = w.job(job);
    assert_eq!(
        (j.lifecycle, j.reconciliation),
        (Lifecycle::Cancelled, Reconciliation::Done)
    );
    // The provider had stored it before the first crash. G-5: the copy is kept, adopted into the
    // catalog and flagged, never deleted.
    assert_eq!(w.fake.object_count(), 1);
    assert_eq!(w.objects().len(), 1);
    assert_eq!(w.objects()[0].state, ObjectState::Present);
    assert_eq!(w.conflicts(), vec![ConflictKind::OrphanRemote]);

    // The same, when the provider had stored nothing: nothing is left behind.
    let mut w = fake_world();
    let job = w.upload("b.bin", &data(800, 2), 0);
    crash_at(&w, job, "eng.upload.after_intent");
    recover_startup(&mut w, "engine-2");
    w.engine.cancel_job(&w.env(), job).unwrap();
    crash_at(&w, job, "eng.reconcile.after_start");
    recover_startup(&mut w, "engine-3");
    let out = w.drive(1);
    assert!(
        matches!(out.last(), Some((_, RunOutcome::Cancelled))),
        "{out:?}"
    );
    assert_eq!((w.fake.object_count(), w.conflicts().len()), (0, 0));
    assert!(
        w.objects().iter().all(|o| o.state == ObjectState::Deleted),
        "the abandoned intent is closed"
    );
}

#[test]
fn rr4c_recovery_settles_interrupted_physical_removals_per_provider() {
    let mut w = disk_world();
    w.upload("a.bin", &data(40_000, 4), 0);
    w.drive(1);
    let obj = w.objects()[0].clone();
    // The process died between the trash intent and the provider call.
    with_write(&w.cat.store, |r| -> Result<(), RepoError> {
        let mut o = r.get_object(obj.storage_object_id)?.unwrap();
        o.begin_physical_removal(w.clock.now_ms()).unwrap();
        r.update_object(&o)
    })
    .unwrap();
    assert_eq!(
        w.cat.object(obj.storage_object_id).state,
        ObjectState::Deleting
    );
    let report = recover_startup(&mut w, "engine-2");
    assert_eq!((report.providers_settled, report.providers_failed), (1, 0));
    assert_eq!(
        w.cat.object(obj.storage_object_id).state,
        ObjectState::Present,
        "the provider never moved it: back where it was, nothing deleted"
    );
}

// ------------------------------------------------------------------ RR-5: leases

#[test]
fn rr5_a_foreign_lease_is_recovered_at_startup_but_a_live_lease_is_never_stolen() {
    let mut w = fake_world();
    let job = w.upload("a.bin", &data(500, 1), 0);
    crash_at(&w, job, "eng.upload.after_preflight");
    let lease = w.job(job).lease.clone().unwrap();
    assert_eq!(lease.id, "engine-1");

    // Periodic recovery respects a lease that has not expired, even a foreign one.
    w.restart("engine-2");
    let p = block_on(w.engine.recover(&w.env(), RecoveryMode::Periodic, ctx())).unwrap();
    assert_eq!(p.jobs_recovered, 0);
    assert_eq!(w.job(job).exec, Exec::Running);
    // Once it expired it is stale.
    w.clock.set(lease.expires_at);
    let p = block_on(w.engine.recover(&w.env(), RecoveryMode::Periodic, ctx())).unwrap();
    assert_eq!(p.jobs_recovered, 1);
    assert_eq!(w.job(job).exec, Exec::Runnable);

    // At startup every foreign lease is stale at once (E-5), expired or not.
    let mut w = fake_world();
    let job = w.upload("a.bin", &data(500, 1), 0);
    crash_at(&w, job, "eng.upload.after_preflight");
    let now = w.clock.now_ms();
    assert!(
        w.job(job).lease.unwrap().expires_at > now,
        "the lease is still valid"
    );
    let report = recover_startup(&mut w, "engine-2");
    assert_eq!(report.jobs_recovered, 1);
    assert!(w.job(job).updated_at <= now);
    assert_eq!(w.drive(1), vec![(job, RunOutcome::Completed)]);

    // A job that this engine is running right now is never recovered, however old its lease.
    let w = fake_world();
    let job = w.upload("a.bin", &data(500, 1), 0);
    let gate = Gate::new();
    w.fake.set_put_gate(gate.clone());
    let env = w.env();
    let mut fut = Box::pin(w.engine.run_job(&env, job, ctx()));
    start(&mut fut);
    w.clock.advance(10 * w.engine.config.lease_ttl_ms);
    for mode in [RecoveryMode::Periodic, RecoveryMode::Startup] {
        let r = block_on(w.engine.recover(&env, mode, ctx())).unwrap();
        assert_eq!(r.jobs_recovered, 0, "{mode:?}");
        assert_eq!(w.job(job).exec, Exec::Running);
    }
    gate.open();
    assert_eq!(block_on(fut).unwrap(), RunOutcome::Completed);
}

// ------------------------------------------------------------------ RR-6: download killed mid-write

#[test]
fn rr6_a_download_killed_mid_write_never_shows_a_partial_file() {
    let mut w = disk_world();
    let bytes = data(300_000, 8);
    w.upload("a.bin", &bytes, 0);
    w.drive(1);
    let obj = w.objects()[0].storage_object_id;
    let out = w.work.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let target = out.join("copy.bin");
    let dl = w
        .engine
        .enqueue_download(&w.env(), obj, target.clone(), 0)
        .unwrap()
        .job()
        .job_id;
    // The process dies after the preflight, while a half-written temporary file lies there.
    std::fs::write(out.join("copy.bin.pcs-part"), &bytes[..1234]).unwrap();
    crash_at(&w, dl, "eng.download.after_preflight");
    assert!(!target.exists(), "never visible as complete (INV-09)");
    let report = recover_startup(&mut w, "engine-2");
    assert_eq!(report.partial_files_removed, 1);
    assert!(!target.exists() && names(&out).is_empty());
    assert_eq!(w.drive(1), vec![(dl, RunOutcome::Completed)]);
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    assert_eq!(names(&out), ["copy.bin"]);
}

// ------------------------------------------------------------------ RR-7: model-based test

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// One scheduling round that stops at the first simulated crash. `true`: the process died.
fn round_until_crash(w: &W, point: Option<&'static str>) -> bool {
    let env = w.env();
    w.engine.apply_platform_policy(&env).unwrap();
    let plan = w.engine.plan(&env).unwrap();
    w.engine.apply_exhausted(&env, &plan.exhausted).unwrap();
    for id in plan.settle.iter().chain(&plan.run) {
        let c = point.map_or_else(ctx, crash_ctx);
        match block_on(w.engine.run_job(&env, *id, c)) {
            Err(EngineError::Crash(_)) => return true,
            Err(e) => panic!("unexpected engine error: {e}"),
            Ok(_) => {}
        }
    }
    false
}

fn run_model(seed: u64) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut w = fake_world();
    let mut jobs: Vec<JobId> = Vec::new();
    let mut instance = 1;
    let points = [
        "eng.upload.after_preflight",
        "eng.upload.after_intent",
        "eng.upload.after_provider",
        "eng.upload.after_result",
        "eng.reconcile.after_start",
    ];
    for step in 0..40 {
        match rng.below(8) {
            0 | 1 => {
                let n = 1 + rng.below(4000) as usize;
                jobs.push(w.upload(&format!("m{step}.bin"), &data(n, step as u8), 0));
            }
            2 | 3 => {
                let point = (rng.below(2) == 0).then(|| points[rng.below(5) as usize]);
                if round_until_crash(&w, point) {
                    instance += 1;
                    w.restart(&format!("engine-{instance}"));
                    block_on(w.engine.recover(&w.env(), RecoveryMode::Startup, ctx())).unwrap();
                }
            }
            4 => w.clock.advance(rng.below(30 * 60 * 1000) as i64),
            5 => {
                let fault = match rng.below(4) {
                    0 => FakeFault::FailNextPut(ProviderError::Retryable("x".into())),
                    1 => FakeFault::NextPutUnknownButStored,
                    2 => FakeFault::NextPutUnknownNotStored,
                    _ => FakeFault::FailNextVerify(ProviderError::Retryable("x".into())),
                };
                w.fake.push_fault(fault);
            }
            6 if !jobs.is_empty() => {
                let id = jobs[rng.below(jobs.len() as u64) as usize];
                let _ = if rng.below(2) == 0 {
                    w.engine.cancel_job(&w.env(), id)
                } else {
                    w.engine.pause_job(&w.env(), id)
                };
            }
            _ => {
                let _ = block_on(w.engine.recover(&w.env(), RecoveryMode::Periodic, ctx()));
            }
        }
    }
    // Heal: restart once more, resume everything, let time pass until nothing is active.
    instance += 1;
    w.restart(&format!("engine-{instance}"));
    block_on(w.engine.recover(&w.env(), RecoveryMode::Startup, ctx())).unwrap();
    for _ in 0..80 {
        w.clock.advance(20 * 60 * 1000);
        for id in &jobs {
            if w.job(*id).exec == Exec::Paused {
                w.engine.resume_job(&w.env(), *id).unwrap();
            }
        }
        round_until_crash(&w, None);
        if with_read(&w.cat.store, |r| r.active_jobs())
            .unwrap()
            .is_empty()
        {
            break;
        }
    }
    let left: Vec<TransferJob> = with_read(&w.cat.store, |r| r.active_jobs()).unwrap();
    assert!(
        left.is_empty(),
        "seed {seed}: jobs did not settle: {left:?}"
    );
    check_invariants(&w, &jobs, seed);
}

fn check_invariants(w: &W, jobs: &[JobId], seed: u64) {
    let all: Vec<TransferJob> = jobs.iter().map(|j| w.job(*j)).collect();
    let markers: std::collections::HashSet<String> = jobs
        .iter()
        .map(|j| {
            format!(
                "pcs-up-{}",
                j.as_bytes()
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            )
        })
        .collect();
    for j in &all {
        j.validate()
            .unwrap_or_else(|e| panic!("seed {seed}: invalid job {j:?}: {e}"));
    }
    let provider = w.registry.provider(w.cat.provider).unwrap();
    let mut on_provider = 0;
    for o in w.objects() {
        assert!(
            !o.intent_marker.is_empty() && markers.contains(&o.intent_marker),
            "seed {seed}: an object without an intent record: {o:?}"
        );
        let n = copies(w, &o.intent_marker);
        assert!(
            n <= 1,
            "seed {seed}: duplicate copies of {}",
            o.intent_marker
        );
        on_provider += n;
        if o.verification == Verification::VerifiedHash {
            assert_eq!(o.state, ObjectState::Present, "seed {seed}: {o:?}");
            let mut report = None;
            for _ in 0..3 {
                report =
                    block_on(provider.verify(o.locator.clone().unwrap(), VerifyLevel::Hash, ctx()))
                        .ok();
                if report.is_some() {
                    break;
                }
            }
            assert_eq!(
                report.and_then(|r| r.payload_hash),
                o.payload_hash,
                "seed {seed}: VERIFIED_HASH without a matching copy: {o:?}"
            );
        }
    }
    assert_eq!(
        on_provider,
        w.fake.object_count(),
        "seed {seed}: a provider object without a catalog record (orphan)"
    );
    for j in &all {
        if j.lifecycle == Lifecycle::Completed {
            let o = w.cat.object(j.target_object_id.unwrap());
            assert_eq!(
                (o.state, o.verification),
                (ObjectState::Present, Verification::VerifiedHash),
                "seed {seed}: a completed upload without a verified copy"
            );
        }
        assert!(
            !(j.is_upload() && j.remote_outcome == RemoteOutcome::InFlight),
            "seed {seed}: settled with an unknown outcome"
        );
    }
}

#[test]
fn rr7_random_crashes_faults_and_controls_keep_the_catalog_invariants() {
    for seed in 1..=40 {
        run_model(seed);
    }
}

// ------------------------------------------------------------------ RR-8: the database rejects illegal rows

#[test]
fn rr8_the_database_itself_rejects_guard_violations() {
    let w = fake_world();
    let job = w.upload("a.bin", &data(100, 1), 0);
    let base = w.job(job);
    let update = |j: &TransferJob| with_write(&w.cat.store, |r| r.update_job(j));

    // G-1: an in-flight upload that is not running must await reconciliation.
    let mut bad = base.clone();
    bad.remote_outcome = RemoteOutcome::InFlight;
    bad.reconciliation = Reconciliation::None;
    assert!(update(&bad).is_err(), "G-1");
    let mut ok = bad.clone();
    ok.reconciliation = Reconciliation::Required;
    assert!(
        update(&ok).is_ok(),
        "the same row with reconciliation REQUIRED is legal"
    );

    // G-4 (and G-5): never terminal while the outcome is unknown.
    for (life, failure) in [
        (Lifecycle::Failed, FailureClass::Permanent),
        (Lifecycle::Cancelled, FailureClass::None),
        (Lifecycle::Completed, FailureClass::None),
    ] {
        let mut bad = ok.clone();
        bad.lifecycle = life;
        bad.failure = failure;
        bad.reconciliation = Reconciliation::Done;
        bad.lease = None;
        assert!(update(&bad).is_err(), "G-4: {life:?} while in flight");
    }
    // The row is unchanged by the refused updates.
    assert_eq!(w.job(job).lifecycle, Lifecycle::Active);

    // INV-08: one active job per key, also for a second row inserted directly.
    let mut twin = base.clone();
    twin.job_id = JobId::from_bytes([0x77; 16]);
    assert!(
        with_write(&w.cat.store, |r| r.insert_job(&twin)).is_err(),
        "one active job per key"
    );
}

// ------------------------------------------------------------------ RR-9: download publication window (H-2)

fn uploaded_object(w: &W, name: &str, bytes: &[u8]) -> StorageObjectId {
    w.upload(name, bytes, 0);
    w.drive(1);
    w.objects()[0].storage_object_id
}

fn download_to(w: &W, obj: StorageObjectId, target: &std::path::Path) -> JobId {
    w.engine
        .enqueue_download(&w.env(), obj, target.to_path_buf(), 0)
        .unwrap()
        .job()
        .job_id
}

#[test]
fn rr9_a_crash_at_every_download_transition_ends_with_the_file_once_and_the_job_complete() {
    let points = [
        "eng.download.after_preflight",
        "eng.download.after_provider",
        "eng.download.before_publish",
        "eng.download.after_publish",
    ];
    for point in points {
        let mut w = disk_world();
        let bytes = data(400_000, 6);
        let obj = uploaded_object(&w, "a.bin", &bytes);
        let out = w.work.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let target = out.join("copy.bin");
        let dl = download_to(&w, obj, &target);
        crash_at(&w, dl, point);
        let published = point == "eng.download.after_publish";
        assert_eq!(target.exists(), published, "{point}");
        if published {
            assert_eq!(std::fs::read(&target).unwrap(), bytes, "{point}");
            assert_eq!(
                w.job(dl).lifecycle,
                Lifecycle::Active,
                "{point}: the job does not know yet"
            );
        }

        let report = recover_startup(&mut w, "engine-2");
        assert_eq!(report.jobs_recovered, 1, "{point}");
        assert_eq!(report.downloads_adopted, usize::from(published), "{point}");
        if published {
            // Reconciled at once from the file system state: no second download, no conflict.
            assert_eq!(w.job(dl).lifecycle, Lifecycle::Completed, "{point}");
            assert!(w.drive(1).is_empty(), "{point}: nothing is left to run");
        } else {
            assert_eq!(w.drive(1), vec![(dl, RunOutcome::Completed)], "{point}");
        }
        assert_eq!(std::fs::read(&target).unwrap(), bytes, "{point}");
        assert_eq!(
            names(&out),
            ["copy.bin"],
            "{point}: no temporary file is left"
        );
        assert!(w.conflicts().is_empty(), "{point}: {:?}", w.conflicts());
    }
}

#[test]
fn rr9b_a_published_file_that_changed_before_recovery_is_kept_and_reported_never_overwritten() {
    for change in ["same size, other bytes", "other size"] {
        let mut w = disk_world();
        let bytes = data(300_000, 3);
        let obj = uploaded_object(&w, "a.bin", &bytes);
        let out = w.work.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let target = out.join("copy.bin");
        let dl = download_to(&w, obj, &target);
        crash_at(&w, dl, "eng.download.after_publish");
        // The user edits the published file before PCS restarts.
        let edited = if change == "other size" {
            data(10, 9)
        } else {
            let mut e = bytes.clone();
            e[1000] ^= 0xFF;
            e
        };
        std::fs::write(&target, &edited).unwrap();

        let report = recover_startup(&mut w, "engine-2");
        assert_eq!(report.downloads_adopted, 0, "{change}");
        let out_run = w.drive(1);
        assert_eq!(
            out_run,
            vec![(
                dl,
                RunOutcome::Failed {
                    code: "TARGET_EXISTS".into()
                }
            )],
            "{change}"
        );
        assert_eq!(
            std::fs::read(&target).unwrap(),
            edited,
            "{change}: the edited file is untouched"
        );
        assert!(
            w.conflicts().contains(&ConflictKind::NameCollision),
            "{change}"
        );
        assert_eq!(names(&out), ["copy.bin"], "{change}");
    }
}

#[test]
fn rr9c_an_unrelated_file_that_appeared_at_the_target_is_never_replaced_or_adopted() {
    let mut w = disk_world();
    let bytes = data(250_000, 4);
    let obj = uploaded_object(&w, "a.bin", &bytes);
    let out = w.work.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let target = out.join("copy.bin");
    let dl = download_to(&w, obj, &target);
    // The process dies with the verified temporary file ready. Meanwhile another program creates
    // a different file at the target.
    crash_at(&w, dl, "eng.download.before_publish");
    std::fs::write(&target, b"somebody else's file").unwrap();
    let report = recover_startup(&mut w, "engine-2");
    assert_eq!(report.downloads_adopted, 0);
    assert_eq!(
        w.drive(1),
        vec![(
            dl,
            RunOutcome::Failed {
                code: "TARGET_EXISTS".into()
            }
        )]
    );
    assert_eq!(std::fs::read(&target).unwrap(), b"somebody else's file");
    assert!(w.conflicts().contains(&ConflictKind::NameCollision));
    assert_eq!(names(&out), ["copy.bin"], "the temporary file is gone too");
}

#[test]
fn rr9d_a_file_that_merely_looks_like_a_temporary_name_is_not_removed() {
    // Recovery removes the temporary file of the job it recovers, by the exact name the engine
    // used for that job. A neighbouring file with a similar name belongs to someone else.
    let mut w = disk_world();
    let obj = uploaded_object(&w, "a.bin", &data(5000, 1));
    let out = w.work.path().join("out");
    std::fs::create_dir(&out).unwrap();
    let target = out.join("copy.bin");
    std::fs::write(out.join("copy.bin.pcs-part.bak"), b"keep me").unwrap();
    std::fs::write(out.join("other.bin.pcs-part"), b"keep me too").unwrap();
    let dl = download_to(&w, obj, &target);
    crash_at(&w, dl, "eng.download.before_publish");
    recover_startup(&mut w, "engine-2");
    w.drive(1);
    assert_eq!(
        names(&out),
        ["copy.bin", "copy.bin.pcs-part.bak", "other.bin.pcs-part"]
    );
    assert_eq!(
        std::fs::read(out.join("copy.bin.pcs-part.bak")).unwrap(),
        b"keep me"
    );
    assert_eq!(
        std::fs::read(out.join("other.bin.pcs-part")).unwrap(),
        b"keep me too"
    );
}
