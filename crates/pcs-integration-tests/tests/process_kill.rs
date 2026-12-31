//! H-5 (M3.7): real process termination. A child process (this same test binary, started with an
//! environment variable) runs one operation against a disk-backed SQLite catalog and real Local Disk
//! roots and stops at a named checkpoint by printing a marker and waiting. The parent then kills the
//! child (`TerminateProcess` on Windows, `SIGKILL` elsewhere), opens the same database and folders
//! from scratch, recovers, and checks what was really persisted.
//!
//! What this is and is not: the child dies without running any destructor, flush or close, and the
//! files and the SQLite write-ahead log are whatever the operating system had at that moment. That
//! tests process termination. It does **not** test power loss or a crash of the operating system:
//! data that the OS had not yet written to the device is still visible to the reopening process
//! here, and `fsync` behaviour of the device is not exercised. Power-loss safety is not claimed.
mod common;

use pcs_application::delete::{DeleteDeps, DeleteError};
use pcs_application::locks::ItemLocks;
use pcs_application::physical::{
    purge_storage_object, recover_physical_removals, restore_storage_object, trash_storage_object,
};
use pcs_application::transfer::*;
use pcs_domain::catalog::{Folder, Owner};
use pcs_domain::delete::Confirmation;
use pcs_domain::enums::*;
use pcs_domain::{AccountId, AssetId, FolderId, JobId, OwnerId, ProviderId, StorageObjectId};
use pcs_infra_localdisk::{LocalDiskConfig, LocalDiskFiles, LocalDiskProvider, NoHooks, RootKind};
use pcs_infra_sqlite::SqliteStore;
use pcs_ports::*;
use pcs_testkit::*;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

const T0: i64 = 1_000_000;

fn ctx() -> OpContext {
    OpContext::new("pk", "pk")
}

fn data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| ((i % 251) as u8).wrapping_add(seed))
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex16(s: &str) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex");
    }
    out
}

struct Dirs {
    db: PathBuf,
    root: PathBuf,
    work: PathBuf,
}

impl Dirs {
    fn new(t: &TestDir) -> Self {
        let d = Self {
            db: t.path().join("db/catalog.db"),
            root: t.path().join("root"),
            work: t.path().join("work"),
        };
        std::fs::create_dir_all(d.db.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&d.work).unwrap();
        d
    }
}

fn owner_id() -> OwnerId {
    OwnerId::from_bytes([0x71; 16])
}
fn provider_id() -> ProviderId {
    ProviderId::from_bytes([0x72; 16])
}

/// One "process": the database, the root and an engine, opened from the files.
struct World {
    store: SqliteStore,
    registry: MapRegistry,
    files: LocalDiskFiles,
    platform: ScriptedExecution,
    diag: MemoryDiagnostics,
    clock: ManualClock,
    ids: SeqIds,
    engine: Engine,
    locks: ItemLocks,
}

fn open_world(d: &Dirs, id_prefix: u64, instance: &str, first_time: bool) -> World {
    let (store, _) = SqliteStore::open(&d.db, 1).expect("open the catalog");
    if first_time {
        let root = FolderId::from_bytes([0x73; 16]);
        with_write(&store, |r| {
            r.insert_owner(&Owner {
                owner_id: owner_id(),
                display_name: "Me".into(),
                created_at: 1,
                updated_at: 1,
                revision: 1,
            })?;
            r.insert_folder(&Folder::new_root(
                root,
                owner_id(),
                CasePolicy::Insensitive,
                1,
            ))?;
            common::insert_provider_row(
                r,
                owner_id(),
                AccountId::from_bytes([0x74; 16]),
                provider_id(),
            )
        })
        .expect("seed the catalog");
    }
    let cfg = LocalDiskConfig::default();
    let (p, _) =
        LocalDiskProvider::open(&d.root, RootKind::Managed, cfg.clone(), Arc::new(NoHooks))
            .expect("open the root");
    let registry = MapRegistry::new();
    registry.add(provider_id(), Arc::new(p));
    World {
        store,
        registry,
        files: LocalDiskFiles::new(&cfg, Arc::new(NoHooks)),
        platform: ScriptedExecution::new(),
        diag: MemoryDiagnostics::new(),
        clock: ManualClock::new(T0),
        ids: SeqIds::new(id_prefix),
        engine: Engine::new(EngineConfig::new(instance)),
        locks: ItemLocks::new(),
    }
}

impl World {
    fn env(&self) -> EngineEnv<'_> {
        EngineEnv {
            store: &self.store,
            clock: &self.clock,
            ids: &self.ids,
            providers: &self.registry,
            files: &self.files,
            platform: &self.platform,
            diag: &self.diag,
        }
    }
    fn deps(&self) -> DeleteDeps<'_> {
        DeleteDeps {
            store: &self.store,
            clock: &self.clock,
            ids: &self.ids,
            providers: &self.registry,
            locks: &self.locks,
        }
    }
    fn job(&self, id: JobId) -> pcs_domain::transfer::TransferJob {
        with_read(&self.store, |r| r.get_job(id)).unwrap().unwrap()
    }
    fn objects(&self) -> Vec<pcs_domain::storage::StorageObject> {
        with_read(&self.store, |r| r.read_snapshot())
            .unwrap()
            .storage_objects
    }
    fn conflicts(&self) -> usize {
        with_read(&self.store, |r| r.open_conflicts())
            .unwrap()
            .len()
    }
    fn copies(&self, marker: &str) -> usize {
        let p = self.registry.provider(provider_id()).unwrap();
        block_on(p.find_by_marker(marker.to_string(), ctx()))
            .unwrap()
            .len()
    }
    fn prepare_asset(&self, src: &Path, name: &str) -> AssetId {
        block_on(self.engine.prepare_upload(
            &self.env(),
            owner_id(),
            src.to_path_buf(),
            name,
            ctx(),
        ))
        .unwrap()
    }
    fn drive(&self) -> Vec<(JobId, RunOutcome)> {
        let mut all = Vec::new();
        for _ in 0..40 {
            let env = self.env();
            self.engine.apply_platform_policy(&env).unwrap();
            let plan = self.engine.plan(&env).unwrap();
            self.engine.apply_exhausted(&env, &plan.exhausted).unwrap();
            let ids: Vec<JobId> = plan.settle.iter().chain(&plan.run).copied().collect();
            if ids.is_empty() {
                return all;
            }
            for id in ids {
                let r = block_on(self.engine.run_job(&env, id, ctx())).unwrap();
                all.push((id, r));
            }
        }
        panic!("did not settle: {all:?}");
    }
    fn recover_startup(&self) -> RecoveryReport {
        block_on(
            self.engine
                .recover(&self.env(), RecoveryMode::Startup, ctx()),
        )
        .unwrap()
    }
}

// ------------------------------------------------------------------ the child process

/// Stops the process at the named point: prints a marker, then waits to be killed.
#[derive(Debug)]
struct BlockAt(String);
impl Failpoints for BlockAt {
    fn hit(&self, name: &'static str) -> Result<(), Crash> {
        if name == self.0 {
            let mut out = std::io::stdout();
            // libtest has just printed "test child_entry ... " without a newline.
            let _ = writeln!(out, "\nCHECKPOINT {name}");
            let _ = out.flush();
            // Waits to be killed. A parent that dies leaves the child to end by itself.
            for _ in 0..600 {
                std::thread::sleep(Duration::from_millis(100));
            }
            std::process::exit(3);
        }
        Ok(())
    }
}

fn env_var(k: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| panic!("missing {k}"))
}

/// The entry point of the child. A normal test run skips it (the variable is not set).
#[test]
fn child_entry() {
    let Ok(scenario) = std::env::var("PCS_CHILD_SCENARIO") else {
        return;
    };
    let t = PathBuf::from(env_var("PCS_CHILD_DIR"));
    let d = Dirs {
        db: t.join("db/catalog.db"),
        root: t.join("root"),
        work: t.join("work"),
    };
    let point = env_var("PCS_CHILD_POINT");
    let w = open_world(&d, 0x7100, "child-1", false);
    let c = ctx().with_failpoints(Arc::new(BlockAt(point)));
    match scenario.as_str() {
        "job" => {
            let id = JobId::from_bytes(unhex16(&env_var("PCS_CHILD_ID")));
            let r = block_on(w.engine.run_job(&w.env(), id, c));
            println!("CHILD FINISHED WITHOUT REACHING THE CHECKPOINT: {r:?}");
        }
        "recover_then_run" => {
            w.recover_startup();
            let env = w.env();
            let plan = w.engine.plan(&env).unwrap();
            for id in plan.settle.iter().chain(&plan.run) {
                let _ = block_on(w.engine.run_job(&env, *id, c.clone()));
            }
            println!("CHILD FINISHED WITHOUT REACHING THE CHECKPOINT");
        }
        "trash" | "purge" | "restore" => {
            let o = StorageObjectId::from_bytes(unhex16(&env_var("PCS_CHILD_ID")));
            let conf = Confirmation::ConfirmedIncludingLastCopy;
            let r: Result<(), DeleteError> = match scenario.as_str() {
                "trash" => block_on(trash_storage_object(&w.deps(), o, conf, c)).map(drop),
                "purge" => block_on(purge_storage_object(&w.deps(), o, conf, c)).map(drop),
                _ => block_on(restore_storage_object(&w.deps(), o, None, c)).map(drop),
            };
            println!("CHILD FINISHED WITHOUT REACHING THE CHECKPOINT: {r:?}");
        }
        other => panic!("unknown scenario {other}"),
    }
}

/// Starts the child, waits until it reports the checkpoint, kills it and waits for it to end.
fn run_and_kill(dir: &TestDir, scenario: &str, id: &str, point: &str) {
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(exe)
        .args(["--exact", "child_entry", "--nocapture", "--test-threads=1"])
        .env("PCS_CHILD_SCENARIO", scenario)
        .env("PCS_CHILD_DIR", dir.path())
        .env("PCS_CHILD_POINT", point)
        .env("PCS_CHILD_ID", id)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the child");
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.max(Duration::from_millis(1))) {
            Ok(line) if line.starts_with("CHECKPOINT ") => {
                assert_eq!(line, format!("CHECKPOINT {point}"));
                break;
            }
            Ok(line) => seen.push(line),
            Err(_) => {
                let _ = child.kill();
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = std::io::Read::read_to_string(&mut e, &mut err);
                }
                panic!("the child never reached {point}. stdout: {seen:?} stderr: {err}");
            }
        }
    }
    child.kill().expect("kill the child");
    let status = child.wait().expect("wait for the child");
    assert!(
        !status.success(),
        "the child must have been killed, not exited"
    );
}

// ------------------------------------------------------------------ scenarios

fn seed_upload(d: &Dirs, bytes: &[u8]) -> JobId {
    let w = open_world(d, 0x7000, "setup", true);
    let src = d.work.join("src.bin");
    std::fs::write(&src, bytes).unwrap();
    let asset = w.prepare_asset(&src, "a.bin");
    w.engine
        .enqueue_upload(&w.env(), asset, provider_id(), src, 0)
        .unwrap()
        .job()
        .job_id
}

fn tmp_leftovers(d: &Dirs) -> Vec<String> {
    std::fs::read_dir(d.root.join(".pcs-tmp"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != "PCS-RESERVED.pcs" && n != "README.txt")
        .collect()
}

#[test]
fn pk1_an_upload_killed_at_every_step_ends_with_one_verified_copy() {
    let points = [
        "eng.upload.after_preflight",
        "eng.upload.after_intent",
        "ld.put.after_temp_write",
        "ld.put.before_commit",
        "ld.put.after_link",
        "ld.put.after_commit",
        "eng.upload.after_provider",
        "eng.upload.after_result",
    ];
    for point in points {
        let t = TestDir::new("pcs-pk-upload");
        let d = Dirs::new(&t);
        let bytes = data(700_000, 3);
        let job = seed_upload(&d, &bytes);
        run_and_kill(&t, "job", &hex(&job.as_bytes()), point);

        // A new process, from the files only.
        let w = open_world(&d, 0x7200, "engine-2", false);
        let report = w.recover_startup();
        assert_eq!(report.jobs_recovered, 1, "{point}: {report:?}");
        let out = w.drive();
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
            w.copies(&o.intent_marker),
            1,
            "{point}: exactly one stored copy"
        );
        assert_eq!(w.conflicts(), 0, "{point}: no orphan, no conflict");
        assert!(
            tmp_leftovers(&d).is_empty(),
            "{point}: {:?}",
            tmp_leftovers(&d)
        );
        let p = w.registry.provider(provider_id()).unwrap();
        let tmp = d.work.join("rb.tmp");
        block_on(p.get(
            GetRequest {
                locator: o.locator.clone().unwrap(),
                temp_path: tmp.clone(),
                resume: None,
            },
            ctx(),
        ))
        .unwrap();
        assert_eq!(std::fs::read(tmp).unwrap(), bytes, "{point}");
    }
}

#[test]
fn pk2_a_download_killed_before_and_after_publication_ends_with_the_file_once() {
    for point in [
        "eng.download.after_provider",
        "eng.download.before_publish",
        "eng.download.after_publish",
    ] {
        let t = TestDir::new("pcs-pk-download");
        let d = Dirs::new(&t);
        let bytes = data(500_000, 8);
        // Setup: upload completes normally in the setup process.
        let job = seed_upload(&d, &bytes);
        let w = open_world(&d, 0x7300, "setup-2", false);
        assert!(matches!(w.drive().last(), Some((j, RunOutcome::Completed)) if *j == job));
        let obj = w.objects()[0].storage_object_id;
        let out_dir = d.work.join("out");
        std::fs::create_dir_all(&out_dir).unwrap();
        let target = out_dir.join("copy.bin");
        let dl = w
            .engine
            .enqueue_download(&w.env(), obj, target.clone(), 0)
            .unwrap()
            .job()
            .job_id;
        drop(w);

        run_and_kill(&t, "job", &hex(&dl.as_bytes()), point);
        let published = point == "eng.download.after_publish";
        assert_eq!(target.exists(), published, "{point}");

        let w = open_world(&d, 0x7400, "engine-3", false);
        let report = w.recover_startup();
        assert_eq!(
            report.downloads_adopted,
            usize::from(published),
            "{point}: {report:?}"
        );
        w.drive();
        assert_eq!(w.job(dl).lifecycle, Lifecycle::Completed, "{point}");
        assert_eq!(std::fs::read(&target).unwrap(), bytes, "{point}");
        let mut names: Vec<String> = std::fs::read_dir(&out_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["copy.bin"], "{point}: no temporary file");
        assert_eq!(w.conflicts(), 0, "{point}");
    }
}

#[test]
fn pk3_trash_restore_and_purge_killed_between_intent_and_outcome_are_repaired() {
    // (scenario, checkpoint, state after recovery, which recovery counter moved)
    type Check = fn(&PhysicalRecoveryView) -> bool;
    let cases: [(&str, &str, ObjectState, Check); 5] = [
        (
            "trash",
            "del.trash.after_intent",
            ObjectState::Present,
            |r| r.rolled_back == 1,
        ),
        (
            "trash",
            "del.trash.after_provider",
            ObjectState::Trashed,
            |r| r.trash_completed == 1,
        ),
        (
            "purge",
            "del.purge.after_intent",
            ObjectState::Trashed,
            |r| r.rolled_back == 1,
        ),
        (
            "purge",
            "del.purge.after_provider",
            ObjectState::Deleted,
            |r| r.purge_completed == 1,
        ),
        (
            "restore",
            "del.restore.after_provider",
            ObjectState::Present,
            |r| r.restore_completed == 1,
        ),
    ];
    for (scenario, point, expect, check) in cases {
        let t = TestDir::new("pcs-pk-physical");
        let d = Dirs::new(&t);
        let bytes = data(120_000, 5);
        let job = seed_upload(&d, &bytes);
        let w = open_world(&d, 0x7500, "setup-2", false);
        assert!(matches!(w.drive().last(), Some((j, RunOutcome::Completed)) if *j == job));
        let o = w.objects()[0].storage_object_id;
        if scenario != "trash" {
            block_on(trash_storage_object(
                &w.deps(),
                o,
                Confirmation::ConfirmedIncludingLastCopy,
                ctx(),
            ))
            .unwrap();
        }
        drop(w);

        run_and_kill(&t, scenario, &hex(&o.as_bytes()), point);

        let w = open_world(&d, 0x7600, "engine-2", false);
        let rep = block_on(recover_physical_removals(&w.deps(), provider_id(), ctx())).unwrap();
        let view = PhysicalRecoveryView::from(&rep);
        assert!(check(&view), "{scenario}/{point}: {rep:?}");
        let state = w.objects()[0].state;
        assert_eq!(state, expect, "{scenario}/{point}");
        // Recovery is idempotent, and nothing was lost: a present or trashed object still has bytes.
        let again = block_on(recover_physical_removals(&w.deps(), provider_id(), ctx())).unwrap();
        assert_eq!(
            PhysicalRecoveryView::from(&again).total(),
            0,
            "{scenario}/{point}: {again:?}"
        );
        assert_eq!(w.conflicts(), 0, "{scenario}/{point}");
    }
}

#[test]
fn pk4_a_reconciliation_killed_half_way_is_reconciled_again_after_the_next_start() {
    let t = TestDir::new("pcs-pk-reconcile");
    let d = Dirs::new(&t);
    let bytes = data(300_000, 2);
    let job = seed_upload(&d, &bytes);
    // First kill: the provider has stored the object and the process dies before it learns so.
    run_and_kill(
        &t,
        "job",
        &hex(&job.as_bytes()),
        "eng.upload.after_provider",
    );
    // Second kill: the next start begins reconciling and dies half way.
    run_and_kill(&t, "recover_then_run", "-", "eng.reconcile.after_start");
    // Third start: recovers again and finishes.
    let w = open_world(&d, 0x7700, "engine-3", false);
    let report = w.recover_startup();
    assert_eq!(report.jobs_recovered, 1, "{report:?}");
    assert_eq!(report.reconcile_required, 1, "{report:?}");
    let out = w.drive();
    assert!(
        matches!(out.last(), Some((j, RunOutcome::Completed)) if *j == job),
        "{out:?}"
    );
    let objs = w.objects();
    assert_eq!(objs.len(), 1);
    assert_eq!(
        w.copies(&objs[0].intent_marker),
        1,
        "adopted, never uploaded twice"
    );
    assert_eq!(w.conflicts(), 0);
    assert!(w.job(job).reconciliation != Reconciliation::Required);
}

/// The counters of `PhysicalRecovery`, copied so the table above stays readable.
struct PhysicalRecoveryView {
    trash_completed: usize,
    rolled_back: usize,
    purge_completed: usize,
    restore_completed: usize,
    missing: usize,
}
impl From<&pcs_application::physical::PhysicalRecovery> for PhysicalRecoveryView {
    fn from(r: &pcs_application::physical::PhysicalRecovery) -> Self {
        Self {
            trash_completed: r.trash_completed,
            rolled_back: r.rolled_back,
            purge_completed: r.purge_completed,
            restore_completed: r.restore_completed,
            missing: r.missing,
        }
    }
}
impl PhysicalRecoveryView {
    fn total(&self) -> usize {
        self.trash_completed
            + self.rolled_back
            + self.purge_completed
            + self.restore_completed
            + self.missing
    }
}
