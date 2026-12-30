//! Replication to a second provider (M3.5, decision E-8): RE-1 to RE-4, on a real SQLite catalog.
//! Two real Local Disk roots for the end-to-end paths, two scripted fakes for faults and gates.
mod common;

use common::eng::*;
use pcs_application::delete::{DeleteDeps, DeleteError};
use pcs_application::physical::trash_storage_object;
use pcs_application::transfer::*;
use pcs_domain::delete::Confirmation;
use pcs_domain::enums::*;
use pcs_domain::storage::StorageObject;
use pcs_domain::{AccountId, JobId, ProviderId, StorageObjectId};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskProvider, RootKind};
use pcs_ports::*;
use pcs_testkit::*;
use std::path::PathBuf;
use std::sync::Arc;

fn pid(n: u8) -> ProviderId {
    ProviderId::from_bytes([0xB0 + n; 16])
}

fn add_row(w: &W, p: ProviderId, n: u8) {
    with_write(&w.cat.store, |r| {
        common::insert_provider_row(r, w.cat.owner, AccountId::from_bytes([0xB8 + n; 16]), p)
    })
    .unwrap();
}

/// A second Local Disk managed root as provider 1.
fn add_disk(w: &W) -> ProviderId {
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
fn add_fake(w: &W) -> (ProviderId, Arc<FakeProvider>) {
    let (p, f) = (pid(1), Arc::new(FakeProvider::new()));
    add_row(w, p, 1);
    w.registry.add(p, f.clone());
    (p, f)
}

fn temp_dir(w: &W) -> PathBuf {
    let d = w.work.path().join("tmp");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn leftovers(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

fn replicate(w: &W, from: StorageObjectId, to: ProviderId) -> JobId {
    w.engine
        .enqueue_replication(&w.env(), from, to, temp_dir(w), 0)
        .unwrap()
        .job()
        .job_id
}

fn deps(w: &W) -> DeleteDeps<'_> {
    DeleteDeps {
        store: &w.cat.store,
        clock: &w.clock,
        ids: &w.cat.ids,
        providers: &w.registry,
        locks: &w.engine.locks,
    }
}

fn copy_on(w: &W, p: ProviderId) -> StorageObject {
    w.objects()
        .into_iter()
        .find(|o| o.provider_id == p)
        .expect("a copy on that provider")
}

fn start<F: std::future::Future + Unpin>(fut: &mut F) {
    let waker = CountingWaker::new();
    assert!(
        poll_once(fut, &waker).is_pending(),
        "the worker should be at the gate"
    );
}

// ------------------------------------------------------------------ RE-1

#[test]
fn re1_a_copy_is_replicated_to_a_second_root_and_both_are_verified() {
    let w = disk_world();
    let bytes = data(2 * 1024 * 1024 + 11, 5);
    let job = w.upload("a.bin", &bytes, 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let second = add_disk(&w);

    let rep = replicate(&w, first.storage_object_id, second);
    assert_ne!(rep, job);
    assert_eq!(w.drive(1), vec![(rep, RunOutcome::Completed)]);
    let objs = w.objects();
    assert_eq!(objs.len(), 2, "two storage objects on one asset");
    assert!(objs
        .iter()
        .all(|o| o.asset_id == first.asset_id && o.asset_version == first.asset_version));
    assert!(objs
        .iter()
        .all(|o| (o.state, o.verification) == (ObjectState::Present, Verification::VerifiedHash)));
    let copy = copy_on(&w, second);
    assert_ne!(copy.storage_object_id, first.storage_object_id);
    assert_eq!(copy.payload_hash, first.payload_hash);
    assert_eq!(w.read_back(copy.storage_object_id, "r2.tmp"), bytes);
    assert_eq!(
        w.read_back(first.storage_object_id, "r1.tmp"),
        bytes,
        "the source copy is untouched"
    );
    assert!(
        leftovers(&temp_dir(&w)).is_empty(),
        "RE-4: the temporary file is gone"
    );

    // A second request for the same provider is refused, and so is a copy onto its own provider.
    let again =
        w.engine
            .enqueue_replication(&w.env(), first.storage_object_id, second, temp_dir(&w), 0);
    assert_eq!(again, Err(EngineError::AlreadyOnProvider));
    let same = w.engine.enqueue_replication(
        &w.env(),
        first.storage_object_id,
        first.provider_id,
        temp_dir(&w),
        0,
    );
    assert_eq!(same, Err(EngineError::AlreadyOnProvider));
}

// ------------------------------------------------------------------ RE-2

#[test]
fn re2_the_last_copy_needs_the_strong_confirmation_but_one_of_two_does_not() {
    let w = disk_world();
    w.upload("a.bin", &data(100_000, 2), 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let second = add_disk(&w);
    replicate(&w, first.storage_object_id, second);
    w.drive(1);
    let copy = copy_on(&w, second);

    // Two valid copies: removing one needs no last-copy confirmation (INV-11).
    block_on(trash_storage_object(
        &deps(&w),
        first.storage_object_id,
        Confirmation::Confirmed,
        ctx(),
    ))
    .unwrap();
    assert_eq!(
        w.cat.object(first.storage_object_id).state,
        ObjectState::Trashed
    );
    // Now the other one is the last valid copy.
    let refused = block_on(trash_storage_object(
        &deps(&w),
        copy.storage_object_id,
        Confirmation::Confirmed,
        ctx(),
    ));
    assert!(
        matches!(
            refused,
            Err(DeleteError::ConfirmationRequired {
                removes_last_valid_copy: true
            })
        ),
        "{refused:?}"
    );
    assert_eq!(
        w.cat.object(copy.storage_object_id).state,
        ObjectState::Present
    );
    block_on(trash_storage_object(
        &deps(&w),
        copy.storage_object_id,
        Confirmation::ConfirmedIncludingLastCopy,
        ctx(),
    ))
    .unwrap();
    assert_eq!(
        w.cat.object(copy.storage_object_id).state,
        ObjectState::Trashed
    );
}

#[test]
fn re2b_a_source_being_replicated_cannot_be_trashed_meanwhile() {
    let w = fake_world();
    w.upload("a.bin", &data(3000, 2), 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let (second, dest) = add_fake(&w);
    let rep = replicate(&w, first.storage_object_id, second);
    let gate = Gate::new();
    dest.set_put_gate(gate.clone());
    let env = w.env();
    let mut fut = Box::pin(w.engine.run_job(&env, rep, ctx()));
    start(&mut fut);
    let busy = block_on(trash_storage_object(
        &deps(&w),
        first.storage_object_id,
        Confirmation::ConfirmedIncludingLastCopy,
        ctx(),
    ));
    assert!(matches!(busy, Err(DeleteError::Busy)), "{busy:?}");
    gate.open();
    assert_eq!(block_on(fut).unwrap(), RunOutcome::Completed);
}

// ------------------------------------------------------------------ RE-3

#[test]
fn re3_a_source_that_failed_verification_is_not_replicated() {
    let w = fake_world();
    w.upload("a.bin", &data(4000, 3), 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let (second, dest) = add_fake(&w);

    // Damage found by a verify job: the copy is `FAILED` and cannot be replicated.
    w.fake.corrupt_object(first.locator.as_ref().unwrap());
    let vf = w
        .engine
        .enqueue_verify(&w.env(), first.storage_object_id, 0)
        .unwrap()
        .job()
        .job_id;
    assert_eq!(
        w.drive(1),
        vec![(
            vf,
            RunOutcome::Failed {
                code: "HASH_MISMATCH".into()
            }
        )]
    );
    let r =
        w.engine
            .enqueue_replication(&w.env(), first.storage_object_id, second, temp_dir(&w), 0);
    assert!(matches!(r, Err(EngineError::Invalid(_))), "{r:?}");
    assert!(dest.calls().is_empty(), "nothing reached the destination");

    // Verified when queued, flagged before the job ran: the job fails and nothing is fetched.
    let w = fake_world();
    w.upload("b.bin", &data(4000, 4), 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let (second, dest) = add_fake(&w);
    let rep = replicate(&w, first.storage_object_id, second);
    with_write(&w.cat.store, |r| -> Result<(), RepoError> {
        let mut o = r.get_object(first.storage_object_id)?.unwrap();
        o.record_verification(Verification::Failed, 5).unwrap();
        r.update_object(&o)
    })
    .unwrap();
    let calls_before = w.fake.calls().len();
    assert_eq!(
        w.drive(1),
        vec![(
            rep,
            RunOutcome::Failed {
                code: "SOURCE_NOT_VERIFIED".into()
            }
        )]
    );
    assert_eq!(
        w.fake.calls().len(),
        calls_before,
        "the source was not read"
    );
    assert!(dest.calls().iter().all(|c| *c != "put"));
    assert_eq!(w.objects().len(), 1);
    assert!(leftovers(&temp_dir(&w)).is_empty());
}

#[test]
fn re3b_a_source_whose_bytes_changed_unnoticed_is_caught_before_anything_is_uploaded() {
    let w = fake_world();
    w.upload("a.bin", &data(6000, 6), 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let (second, dest) = add_fake(&w);
    let rep = replicate(&w, first.storage_object_id, second);
    w.fake.corrupt_object(first.locator.as_ref().unwrap());
    assert_eq!(
        w.drive(1),
        vec![(
            rep,
            RunOutcome::Failed {
                code: "SOURCE_HASH_MISMATCH".into()
            }
        )]
    );
    assert!(
        dest.calls().iter().all(|c| *c != "put"),
        "the damaged bytes were never uploaded"
    );
    assert_eq!(dest.object_count(), 0);
    let src = w.cat.object(first.storage_object_id);
    assert_eq!(src.verification, Verification::Failed);
    assert_eq!(w.conflicts(), vec![ConflictKind::RemoteHashMismatch]);
    assert_eq!(src.state, ObjectState::Present, "nothing was deleted");
    assert!(leftovers(&temp_dir(&w)).is_empty());
    assert!(
        w.objects()
            .iter()
            .filter(|o| o.provider_id == second)
            .all(|o| o.state == ObjectState::Deleted),
        "the abandoned intent is closed"
    );
}

// ------------------------------------------------------------------ RE-4

#[test]
fn re4_the_temporary_file_is_bounded_and_removed_on_success_failure_and_cancel() {
    // While the upload runs the temporary file exists, once, with the object's size.
    let w = fake_world();
    let bytes = data(5000, 7);
    w.upload("a.bin", &bytes, 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let (second, dest) = add_fake(&w);
    let rep = replicate(&w, first.storage_object_id, second);
    let gate = Gate::new();
    dest.set_put_gate(gate.clone());
    {
        let env = w.env();
        let mut fut = Box::pin(w.engine.run_job(&env, rep, ctx()));
        start(&mut fut);
        let files = leftovers(&temp_dir(&w));
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(files[0].starts_with("pcs-rep-") && files[0].ends_with(".tmp"));
        assert_eq!(
            std::fs::metadata(temp_dir(&w).join(&files[0]))
                .unwrap()
                .len(),
            bytes.len() as u64
        );
        // Cancel mid-transfer (RE-4, cancel): the file is gone when the job has ended.
        let j = w.engine.cancel_job(&env, rep).unwrap();
        assert_eq!(j.exec, Exec::Cancelling);
        gate.open();
        assert_eq!(block_on(fut).unwrap(), RunOutcome::Cancelled);
    }
    assert!(
        leftovers(&temp_dir(&w)).is_empty(),
        "removed after a cancel"
    );
    assert_eq!(dest.object_count(), 0);

    // Failure: the destination refuses for good.
    let (third, dest3) = {
        let p = pid(2);
        let f = Arc::new(FakeProvider::new());
        add_row(&w, p, 2);
        w.registry.add(p, f.clone());
        (p, f)
    };
    dest3.push_fault(FakeFault::FailNextPut(ProviderError::Permanent(
        "no".into(),
    )));
    let rep3 = replicate(&w, first.storage_object_id, third);
    assert_eq!(
        w.drive(1),
        vec![(
            rep3,
            RunOutcome::Failed {
                code: "PERMANENT".into()
            }
        )]
    );
    assert!(
        leftovers(&temp_dir(&w)).is_empty(),
        "removed after a failure"
    );

    // Cancelled before it ever started: nothing was fetched, nothing is left.
    let rep4 = {
        // Upload and replicate a fresh asset so the key is new.
        w.upload("b.bin", &data(100, 1), 0);
        w.drive(1);
        let o = w
            .objects()
            .into_iter()
            .find(|o| o.asset_id != first.asset_id && o.provider_id == w.cat.provider)
            .unwrap();
        replicate(&w, o.storage_object_id, second)
    };
    w.engine.cancel_job(&w.env(), rep4).unwrap();
    assert_eq!(w.job(rep4).lifecycle, Lifecycle::Cancelled);
    assert!(leftovers(&temp_dir(&w)).is_empty());

    // Success after a transient failure: the file survives the retry and is gone at the end.
    let rep5 = {
        let o = w
            .objects()
            .into_iter()
            .find(|o| o.asset_id != first.asset_id && o.provider_id == w.cat.provider)
            .unwrap();
        // The cancelled job above freed the key, so a new job is possible.
        replicate(&w, o.storage_object_id, second)
    };
    dest.push_fault(FakeFault::FailNextPut(ProviderError::Retryable(
        "blip".into(),
    )));
    let first_round = w.round(1);
    assert!(
        matches!(first_round[0].1, RunOutcome::Retry { .. }),
        "{first_round:?}"
    );
    w.clock.advance(20 * 60 * 1000);
    assert_eq!(w.drive(1), vec![(rep5, RunOutcome::Completed)]);
    assert!(leftovers(&temp_dir(&w)).is_empty(), "removed after success");
}

#[test]
fn re4b_a_replication_killed_after_the_fetch_resumes_after_a_restart_and_leaves_no_file() {
    let mut w = disk_world();
    let bytes = data(300_000, 9);
    w.upload("a.bin", &bytes, 0);
    w.drive(1);
    let first = w.objects()[0].clone();
    let second = add_disk(&w);
    let rep = replicate(&w, first.storage_object_id, second);
    let point = "eng.upload.after_preflight";
    let r = block_on(w.engine.run_job(
        &w.env(),
        rep,
        ctx().with_failpoints(Arc::new(ScriptedFailpoints::crash_at(&[point]))),
    ));
    assert_eq!(r, Err(EngineError::Crash(point)));
    assert_eq!(
        leftovers(&temp_dir(&w)).len(),
        1,
        "the fetched file is there when the process dies"
    );

    w.restart("engine-2");
    let report = block_on(w.engine.recover(&w.env(), RecoveryMode::Startup, ctx())).unwrap();
    assert_eq!(report.jobs_recovered, 1);
    assert_eq!(w.drive(1), vec![(rep, RunOutcome::Completed)]);
    assert!(leftovers(&temp_dir(&w)).is_empty());
    let copy = copy_on(&w, second);
    assert_eq!(copy.verification, Verification::VerifiedHash);
    assert_eq!(w.read_back(copy.storage_object_id, "r2.tmp"), bytes);
    assert_eq!(w.objects().len(), 2, "no duplicate object");
}
