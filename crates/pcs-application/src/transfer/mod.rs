//! The transfer engine, part 1: configuration, job creation, control and scheduling (M3.3).
//!
//! The engine is runtime-free (decision E-1). It never sleeps and never spawns: `Engine::plan` is a
//! decision function, `Engine::run_job` is an async function that does one attempt of one job, and
//! whoever owns an executor (the test driver now, the composition root later) calls them. A retry
//! only sets `next_attempt_at`. The job state machine of `pcs-domain` is the only way a job changes
//! state, and every change is a read-modify-write inside one short transaction, so the control
//! calls (cancel, pause) and the worker of a running job cannot overwrite each other.
use crate::catalog::CatalogError;
use crate::locks::ItemLocks;
use pcs_domain::catalog::FileAsset;
use pcs_domain::enums::{
    AssetStatus, Exec, Lifecycle, ObjectState, Operation, Phase, Reconciliation, Verification,
};
use pcs_domain::transfer::{idempotency_key, JobEvent, Lease, SuspendReason, TransferJob};
use pcs_domain::{AssetId, DomainError, JobId, Millis, OwnerId, ProviderId, StorageObjectId};
use pcs_ports::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

mod recover;
mod run;
pub use recover::{RecoveryMode, RecoveryReport};
pub use run::RunOutcome;

/// Policy knobs. The defaults are the constants of ADR-0011 (decision E-9).
#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Names this engine instance. A lease holds it, and a lease of another instance is stale (E-5).
    pub instance_id: String,
    pub lease_ttl_ms: i64,
    pub max_attempts: u32,
    pub backoff_base_ms: i64,
    pub backoff_factor: i64,
    pub backoff_cap_ms: i64,
    /// Jitter as a percentage of the delay, applied in both directions.
    pub jitter_percent: i64,
    pub max_running: usize,
    pub max_running_per_provider: usize,
}

impl EngineConfig {
    pub fn new(instance_id: &str) -> Self {
        Self {
            instance_id: instance_id.to_string(),
            lease_ttl_ms: 120_000,
            max_attempts: 8,
            backoff_base_ms: 5_000,
            backoff_factor: 2,
            backoff_cap_ms: 15 * 60 * 1_000,
            jitter_percent: 20,
            max_running: 4,
            max_running_per_provider: 2,
        }
    }
}

/// The ports the engine uses.
pub struct EngineEnv<'a> {
    pub store: &'a dyn Store,
    pub clock: &'a dyn Clock,
    pub ids: &'a dyn IdGenerator,
    pub providers: &'a dyn ProviderRegistry,
    pub files: &'a dyn LocalFiles,
    pub platform: &'a dyn PlatformExecution,
    pub diag: &'a dyn Diagnostics,
}

impl std::fmt::Debug for EngineEnv<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineEnv").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EngineError {
    NotFound(&'static str),
    /// The request itself is not acceptable (nothing was created).
    Invalid(&'static str),
    /// The asset already has a copy of this version on that provider (use replication to add one).
    AlreadyOnProvider,
    /// The state machine does not allow the event in the job's current state.
    Illegal(String),
    UnknownProvider,
    Provider(ProviderError),
    Repo(RepoError),
    Catalog(CatalogError),
    /// A failpoint simulated process death (tests only).
    Crash(&'static str),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound(w) => write!(f, "{w} not found"),
            Self::Invalid(w) => write!(f, "{w}"),
            Self::AlreadyOnProvider => write!(f, "this version is already stored on that provider"),
            Self::Illegal(m) => write!(f, "{m}"),
            Self::UnknownProvider => write!(f, "the provider is not available"),
            Self::Provider(e) => write!(f, "provider: {e}"),
            Self::Repo(e) => write!(f, "catalog error: {e}"),
            Self::Catalog(e) => write!(f, "{e}"),
            Self::Crash(p) => write!(f, "simulated crash at {p}"),
        }
    }
}
impl std::error::Error for EngineError {}
impl From<RepoError> for EngineError {
    fn from(e: RepoError) -> Self {
        Self::Repo(e)
    }
}
impl From<DomainError> for EngineError {
    fn from(e: DomainError) -> Self {
        Self::Illegal(e.to_string())
    }
}
impl From<TransitionError> for EngineError {
    fn from(e: TransitionError) -> Self {
        match e {
            TransitionError::NotFound => Self::NotFound("job"),
            TransitionError::Illegal(m) => Self::Illegal(m),
            TransitionError::Repo(e) => Self::Repo(e),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TransitionError {
    NotFound,
    Illegal(String),
    Repo(RepoError),
}
impl From<RepoError> for TransitionError {
    fn from(e: RepoError) -> Self {
        Self::Repo(e)
    }
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn state_text(j: &TransferJob) -> String {
    format!(
        "{}/{}/{}",
        j.lifecycle.as_str(),
        j.phase.as_str(),
        j.exec.as_str()
    )
}

fn event_name(e: &JobEvent) -> &'static str {
    use JobEvent as E;
    match e {
        E::Schedule { .. } => "Schedule",
        E::PreflightOk => "PreflightOk",
        E::SkipToVerify => "SkipToVerify",
        E::PermanentError { .. } => "PermanentError",
        E::ProviderBegan => "ProviderBegan",
        E::ProviderStored => "ProviderStored",
        E::VerifyOk => "VerifyOk",
        E::VerifyMismatch { .. } => "VerifyMismatch",
        E::TransientError { .. } => "TransientError",
        E::RateLimited { .. } => "RateLimited",
        E::ConnectionLost => "ConnectionLost",
        E::Suspend(_) => "Suspend",
        E::Resume(_) => "Resume",
        E::UserPause => "UserPause",
        E::UserResume => "UserResume",
        E::UserCancel => "UserCancel",
        E::CancelDone => "CancelDone",
        E::Exhaust => "Exhaust",
        E::RecoverStaleLease => "RecoverStaleLease",
        E::ReconcileStart { .. } => "ReconcileStart",
        E::ReconcileFound => "ReconcileFound",
        E::ReconcileAbsent => "ReconcileAbsent",
        E::ReconcileDuplicate => "ReconcileDuplicate",
        E::ProviderRejected => "ProviderRejected",
        E::OutcomeUnknown => "OutcomeUnknown",
        E::AdoptPublished => "AdoptPublished",
    }
}

fn id16(j: JobId) -> [u8; 16] {
    j.as_bytes()
}

/// Applies `ev` to the latest stored state of the job inside the caller's transaction, stores the
/// result and appends the audit event. Fails without writing if the machine refuses.
pub(crate) fn transition_in(
    r: &dyn Repos,
    diag: &dyn Diagnostics,
    id: JobId,
    ev: JobEvent,
    now: Millis,
) -> Result<TransferJob, TransitionError> {
    let j = r.get_job(id)?.ok_or(TransitionError::NotFound)?;
    let name = event_name(&ev);
    let n = j
        .apply(ev, now)
        .map_err(|e| TransitionError::Illegal(e.to_string()))?;
    r.update_job(&n)?;
    r.append_job_event(id, name, &state_text(&j), &state_text(&n), now)?;
    diag.emit(
        DiagEvent::new(Level::Debug, "job.transition")
            .with("job", DiagValue::Id(id16(id)))
            .with("event", DiagValue::Code(name)),
    );
    Ok(n)
}

pub(crate) fn transition(
    env: &EngineEnv<'_>,
    id: JobId,
    ev: JobEvent,
) -> Result<TransferJob, TransitionError> {
    let now = env.clock.now_ms();
    with_write(env.store, |r| transition_in(r, env.diag, id, ev, now))
}

pub(crate) fn load_job(env: &EngineEnv<'_>, id: JobId) -> Result<TransferJob, EngineError> {
    with_read(env.store, |r| {
        r.get_job(id)?.ok_or(EngineError::NotFound("job"))
    })
}

/// Exponential backoff with jitter. `entropy` is any 64 random-looking bits (an id's bytes), so the
/// function is pure and testable. The result stays within `cap +/- jitter`.
pub fn backoff_ms(cfg: &EngineConfig, attempt: u32, entropy: u64) -> i64 {
    let mut delay = cfg.backoff_base_ms.max(1);
    for _ in 1..attempt.max(1) {
        delay = delay.saturating_mul(cfg.backoff_factor.max(1));
        if delay >= cfg.backoff_cap_ms {
            delay = cfg.backoff_cap_ms;
            break;
        }
    }
    delay = delay.min(cfg.backoff_cap_ms);
    let spread = i64::try_from(entropy % 2001).unwrap_or(0) - 1000; // -1000..=1000
    delay + delay * cfg.jitter_percent * spread / 100_000
}

/// Live progress of one running job. Written by the provider's worker thread with plain atomics (a
/// `ProgressSink` must never block) and read by the UI. The value never goes backwards.
#[derive(Debug, Default)]
pub struct ProgressCell {
    done: AtomicU64,
    total: AtomicU64,
}

impl ProgressCell {
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::SeqCst)
    }
    pub fn total(&self) -> u64 {
        self.total.load(Ordering::SeqCst)
    }
}

impl ProgressSink for ProgressCell {
    fn report(&self, done_bytes: u64, total_bytes: u64) {
        self.done.fetch_max(done_bytes, Ordering::SeqCst);
        self.total.fetch_max(total_bytes, Ordering::SeqCst);
    }
}

struct Live {
    token: CancelToken,
    progress: Arc<ProgressCell>,
}

/// The engine. Its state is only what must not live in the database: which jobs are running in this
/// process (to cancel them), their live progress, and the current per-provider concurrency caps.
pub struct Engine {
    pub config: EngineConfig,
    /// One operation per storage object at a time, shared with the delete use cases (E-11).
    pub locks: ItemLocks,
    live: Mutex<HashMap<JobId, Live>>,
    caps: Mutex<HashMap<ProviderId, usize>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

/// Where an upload's bytes come from.
enum CopySource {
    /// A local file, owned by the user.
    File(PathBuf),
    /// A stored copy on another provider, fetched into a temporary file in `temp_dir`.
    Replica {
        from: StorageObjectId,
        temp_dir: PathBuf,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EnqueueOutcome {
    Created(TransferJob),
    /// An active job with the same idempotency key already exists (INV-08).
    Existing(TransferJob),
}

impl EnqueueOutcome {
    pub fn job(&self) -> &TransferJob {
        match self {
            Self::Created(j) | Self::Existing(j) => j,
        }
    }
}

/// What a scheduling pass decided. Nothing in it has been started.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SchedulePlan {
    /// Jobs to run now, in priority order, within the concurrency limits.
    pub run: Vec<JobId>,
    /// Jobs that must be reconciled or finish cancelling before anything else (also via `run_job`).
    pub settle: Vec<JobId>,
    /// Jobs that used up their attempts. `apply_exhausted` fails them.
    pub exhausted: Vec<JobId>,
}

impl Engine {
    pub fn new(config: EngineConfig) -> Self {
        Self {
            config,
            locks: ItemLocks::new(),
            live: Mutex::new(HashMap::new()),
            caps: Mutex::new(HashMap::new()),
        }
    }

    fn live_lock(&self) -> std::sync::MutexGuard<'_, HashMap<JobId, Live>> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Done and total bytes of a job running in this process, if any.
    pub fn live_progress(&self, id: JobId) -> Option<(u64, u64)> {
        self.live_lock()
            .get(&id)
            .map(|l| (l.progress.done(), l.progress.total()))
    }

    pub fn is_running_here(&self, id: JobId) -> bool {
        self.live_lock().contains_key(&id)
    }

    pub(crate) fn register(&self, id: JobId, token: CancelToken) -> Arc<ProgressCell> {
        let progress = Arc::new(ProgressCell::default());
        self.live_lock().insert(
            id,
            Live {
                token,
                progress: progress.clone(),
            },
        );
        progress
    }

    pub(crate) fn unregister(&self, id: JobId) {
        self.live_lock().remove(&id);
    }

    /// The concurrency cap for a provider right now (lowered after a rate limit).
    pub fn provider_cap(&self, p: ProviderId) -> usize {
        self.caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&p)
            .copied()
            .unwrap_or(self.config.max_running_per_provider)
    }

    pub(crate) fn reduce_cap(&self, p: ProviderId) {
        let cur = self.provider_cap(p);
        self.caps
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(p, (cur / 2).max(1));
    }

    pub(crate) fn recover_cap(&self, p: ProviderId) {
        let cur = self.provider_cap(p);
        let mut caps = self.caps.lock().unwrap_or_else(|e| e.into_inner());
        if cur < self.config.max_running_per_provider {
            caps.insert(p, cur + 1);
        }
    }

    // ---------------------------------------------------------------- creating jobs

    /// Hashes a source file and records an asset for it (status `IMPORTING`). Nothing is stored at
    /// a provider yet. Pair it with `enqueue_upload`.
    pub async fn prepare_upload(
        &self,
        env: &EngineEnv<'_>,
        owner: OwnerId,
        source: PathBuf,
        original_name: &str,
        ctx: OpContext,
    ) -> Result<AssetId, EngineError> {
        let digest = env
            .files
            .hash_file(source, ctx)
            .await
            .map_err(EngineError::Provider)?;
        let (id, now) = (AssetId::from_bytes(env.ids.new_id()), env.clock.now_ms());
        let asset = FileAsset::new(
            id,
            owner,
            original_name,
            "application/octet-stream",
            digest.size,
            Some(digest.hash),
            now,
        )?;
        with_write(env.store, |r| {
            r.insert_asset(&asset)?;
            Ok::<_, EngineError>(())
        })?;
        Ok(id)
    }

    fn insert_or_existing(
        &self,
        env: &EngineEnv<'_>,
        job: TransferJob,
    ) -> Result<EnqueueOutcome, EngineError> {
        let key = job.idempotency_key.clone();
        let created = job.clone();
        let r = with_write(env.store, |r| {
            if let Some(existing) = r.active_job_by_key(&key)? {
                return Ok::<_, EngineError>(EnqueueOutcome::Existing(existing));
            }
            r.insert_job(&job)?;
            r.append_job_event(job.job_id, "Created", "", &state_text(&job), job.created_at)?;
            Ok(EnqueueOutcome::Created(created))
        });
        match r {
            // A concurrent creator won the unique index between our check and our insert.
            Err(EngineError::Repo(RepoError::Duplicate(_))) => {
                let existing = with_read(env.store, |r| r.active_job_by_key(&key))?;
                existing
                    .map(EnqueueOutcome::Existing)
                    .ok_or(EngineError::Invalid("duplicate key without an active job"))
            }
            other => other,
        }
    }

    /// Queues the upload of an asset's current version to a provider.
    pub fn enqueue_upload(
        &self,
        env: &EngineEnv<'_>,
        asset: AssetId,
        provider: ProviderId,
        source: PathBuf,
        priority: i32,
    ) -> Result<EnqueueOutcome, EngineError> {
        self.enqueue_copy(env, asset, provider, CopySource::File(source), priority)
    }

    /// Queues a copy of a stored, verified object to another provider (M3.5, decision E-8). The
    /// job is an upload whose source is a bounded temporary file in `temp_dir`: the copy is
    /// fetched from the source provider into that file at the start of every attempt, uploaded,
    /// read back and verified like any upload, and the file is removed when the job ends in any
    /// way. The source object stays locked against delete operations while the job runs.
    pub fn enqueue_replication(
        &self,
        env: &EngineEnv<'_>,
        source_object: StorageObjectId,
        destination: ProviderId,
        temp_dir: PathBuf,
        priority: i32,
    ) -> Result<EnqueueOutcome, EngineError> {
        let asset = with_read(env.store, |r| r.get_object(source_object))?
            .ok_or(EngineError::NotFound("storage object"))?
            .asset_id;
        self.enqueue_copy(
            env,
            asset,
            destination,
            CopySource::Replica {
                from: source_object,
                temp_dir,
            },
            priority,
        )
    }

    fn enqueue_copy(
        &self,
        env: &EngineEnv<'_>,
        asset: AssetId,
        provider: ProviderId,
        source: CopySource,
        priority: i32,
    ) -> Result<EnqueueOutcome, EngineError> {
        let (job_id, object_id, now) = (
            JobId::from_bytes(env.ids.new_id()),
            StorageObjectId::from_bytes(env.ids.new_id()),
            env.clock.now_ms(),
        );
        let (path, replica_of) = match &source {
            CopySource::File(p) => (p.clone(), None),
            CopySource::Replica { from, temp_dir } => (
                temp_dir.join(format!("pcs-rep-{}.tmp", hex(&job_id.as_bytes()))),
                Some(*from),
            ),
        };
        let path = path
            .to_str()
            .ok_or(EngineError::Invalid("the source path is not valid Unicode"))?
            .to_string();
        let job = with_read(env.store, |r| {
            let a = r.get_asset(asset)?.ok_or(EngineError::NotFound("asset"))?;
            if a.plaintext_hash.is_none() {
                return Err(EngineError::Invalid("the asset has no recorded hash"));
            }
            if let Some(from) = replica_of {
                let o = r
                    .get_object(from)?
                    .ok_or(EngineError::NotFound("storage object"))?;
                if o.asset_version != a.version {
                    return Err(EngineError::Invalid(
                        "the copy belongs to an older version of the asset",
                    ));
                }
                if o.state != ObjectState::Present || o.verification != Verification::VerifiedHash {
                    return Err(EngineError::Invalid(
                        "only a verified copy can be replicated",
                    ));
                }
                if o.provider_id == provider {
                    return Err(EngineError::AlreadyOnProvider);
                }
            }
            r.get_provider(provider)?
                .ok_or(EngineError::NotFound("provider"))?;
            let key = idempotency_key(
                Operation::Upload,
                asset,
                a.version,
                &hex(&provider.as_bytes()),
            );
            if let Some(existing) = r.active_job_by_key(&key)? {
                return Ok(Err(existing));
            }
            let taken = r.objects_for_asset(asset)?.iter().any(|o| {
                o.provider_id == provider
                    && o.asset_version == a.version
                    && matches!(
                        o.state,
                        ObjectState::Pending
                            | ObjectState::Present
                            | ObjectState::Unknown
                            | ObjectState::Deleting
                    )
            });
            if taken {
                return Err(EngineError::AlreadyOnProvider);
            }
            let mut j = TransferJob::new(
                job_id,
                Operation::Upload,
                asset,
                a.version,
                Some(provider),
                replica_of,
                Some(object_id),
                Some(path),
                key,
                a.size_bytes,
                self.config.max_attempts,
                now,
            );
            j.priority = priority;
            Ok(Ok(j))
        })?;
        match job {
            Ok(j) => self.insert_or_existing(env, j),
            Err(existing) => Ok(EnqueueOutcome::Existing(existing)),
        }
    }

    /// Queues the download of a stored copy to `target`. The target must not exist when the
    /// download finishes: it is never replaced.
    pub fn enqueue_download(
        &self,
        env: &EngineEnv<'_>,
        object: StorageObjectId,
        target: PathBuf,
        priority: i32,
    ) -> Result<EnqueueOutcome, EngineError> {
        let path = target
            .to_str()
            .ok_or(EngineError::Invalid("the target path is not valid Unicode"))?
            .to_string();
        let (job_id, now) = (JobId::from_bytes(env.ids.new_id()), env.clock.now_ms());
        let job = with_read(env.store, |r| {
            let o = r
                .get_object(object)?
                .ok_or(EngineError::NotFound("storage object"))?;
            if !o.is_valid_copy() {
                return Err(EngineError::Invalid("the copy is not available"));
            }
            let key = idempotency_key(Operation::Download, o.asset_id, o.asset_version, &path);
            if let Some(existing) = r.active_job_by_key(&key)? {
                return Ok(Err(existing));
            }
            let mut j = TransferJob::new(
                job_id,
                Operation::Download,
                o.asset_id,
                o.asset_version,
                None,
                Some(object),
                None,
                Some(path.clone()),
                key,
                o.size_bytes,
                self.config.max_attempts,
                now,
            );
            j.priority = priority;
            Ok(Ok(j))
        })?;
        match job {
            Ok(j) => self.insert_or_existing(env, j),
            Err(existing) => Ok(EnqueueOutcome::Existing(existing)),
        }
    }

    /// Queues a read-back verification of a stored copy.
    pub fn enqueue_verify(
        &self,
        env: &EngineEnv<'_>,
        object: StorageObjectId,
        priority: i32,
    ) -> Result<EnqueueOutcome, EngineError> {
        let (job_id, now) = (JobId::from_bytes(env.ids.new_id()), env.clock.now_ms());
        let job = with_read(env.store, |r| {
            let o = r
                .get_object(object)?
                .ok_or(EngineError::NotFound("storage object"))?;
            if o.state != ObjectState::Present {
                return Err(EngineError::Invalid("only a present copy can be verified"));
            }
            let key = idempotency_key(
                Operation::Verify,
                o.asset_id,
                o.asset_version,
                &hex(&object.as_bytes()),
            );
            if let Some(existing) = r.active_job_by_key(&key)? {
                return Ok(Err(existing));
            }
            let mut j = TransferJob::new(
                job_id,
                Operation::Verify,
                o.asset_id,
                o.asset_version,
                None,
                Some(object),
                None,
                None,
                key,
                o.size_bytes,
                self.config.max_attempts,
                now,
            );
            j.priority = priority;
            Ok(Ok(j))
        })?;
        match job {
            Ok(j) => self.insert_or_existing(env, j),
            Err(existing) => Ok(EnqueueOutcome::Existing(existing)),
        }
    }

    // ---------------------------------------------------------------- control

    /// Cancels a job. A running attempt is stopped through its cancellation token. An upload that
    /// might have created an object is reconciled before it ends (G-5), and anything found is kept.
    pub fn cancel_job(&self, env: &EngineEnv<'_>, id: JobId) -> Result<TransferJob, EngineError> {
        let j = transition(env, id, JobEvent::UserCancel)?;
        if let Some(l) = self.live_lock().get(&id) {
            l.token.cancel(); // the worker finishes the cancellation
            return Ok(j);
        }
        if j.reconciliation == Reconciliation::Required {
            return Ok(j); // `run_job` reconciles first, then ends the job
        }
        match transition(env, id, JobEvent::CancelDone) {
            Ok(done) => {
                self.remove_replica_temp(env, id);
                Ok(done)
            }
            Err(TransitionError::Illegal(_)) => load_job(env, id),
            Err(e) => Err(e.into()),
        }
    }

    /// Pauses a job. A running attempt is stopped, and resuming starts the work again from the
    /// beginning (decision E-6).
    pub fn pause_job(&self, env: &EngineEnv<'_>, id: JobId) -> Result<TransferJob, EngineError> {
        let j = transition(env, id, JobEvent::UserPause)?;
        if let Some(l) = self.live_lock().get(&id) {
            l.token.cancel();
        }
        Ok(j)
    }

    pub fn resume_job(&self, env: &EngineEnv<'_>, id: JobId) -> Result<TransferJob, EngineError> {
        Ok(transition(env, id, JobEvent::UserResume)?)
    }

    /// Clears one system suspension reason from every job that has it (for example
    /// `AuthRequired` after the user signed in again).
    pub fn resume_all(
        &self,
        env: &EngineEnv<'_>,
        reason: SuspendReason,
    ) -> Result<usize, EngineError> {
        let now = env.clock.now_ms();
        with_write(env.store, |r| {
            let mut n = 0;
            for j in r.active_jobs()? {
                if j.exec == Exec::Suspended && j.suspend_reasons & reason.bit() != 0 {
                    transition_in(r, env.diag, j.job_id, JobEvent::Resume(reason), now)
                        .map_err(|e| EngineError::Illegal(format!("{e:?}")))?;
                    n += 1;
                }
            }
            Ok(n)
        })
    }

    /// Brings every active job in line with what the platform currently allows: a restriction that
    /// started suspends the jobs, one that ended resumes them. Reasons the platform does not own
    /// (`AuthRequired`, `ProviderDisabled`) are left alone. A running job is suspended too, and its
    /// worker is stopped.
    pub fn apply_platform_policy(&self, env: &EngineEnv<'_>) -> Result<usize, EngineError> {
        const PLATFORM: [SuspendReason; 6] = [
            SuspendReason::AppBackgrounded,
            SuspendReason::NetworkLost,
            SuspendReason::NetworkPolicy,
            SuspendReason::OsTimeLimit,
            SuspendReason::PowerSave,
            SuspendReason::StorageUnavailable,
        ];
        let (policy, now) = (env.platform.policy(), env.clock.now_ms());
        let mut stopped = Vec::new();
        let changed = with_write(env.store, |r| {
            let mut n = 0;
            for j in r.active_jobs()? {
                if j.exec == Exec::Cancelling || j.exec == Exec::Paused {
                    continue;
                }
                for reason in PLATFORM {
                    let wanted = policy.suspend_reasons & reason.bit() != 0;
                    let has = j.suspend_reasons & reason.bit() != 0;
                    let ev = match (wanted, has) {
                        (true, false) => JobEvent::Suspend(reason),
                        (false, true) => JobEvent::Resume(reason),
                        _ => continue,
                    };
                    let was_running = r
                        .get_job(j.job_id)?
                        .is_some_and(|x| x.exec == Exec::Running);
                    if transition_in(r, env.diag, j.job_id, ev, now).is_ok() {
                        n += 1;
                        if was_running {
                            stopped.push(j.job_id);
                        }
                    }
                }
            }
            Ok::<_, EngineError>(n)
        })?;
        for id in stopped {
            if let Some(l) = self.live_lock().get(&id) {
                l.token.cancel();
            }
        }
        Ok(changed)
    }

    // ---------------------------------------------------------------- scheduling

    fn job_provider(r: &dyn Repos, j: &TransferJob) -> Result<Option<ProviderId>, RepoError> {
        if let Some(p) = j.destination_provider_id {
            return Ok(Some(p));
        }
        match j.source_object_id {
            Some(o) => Ok(r.get_object(o)?.map(|o| o.provider_id)),
            None => Ok(None),
        }
    }

    /// Decides what may start now. Read-only. Respects the global and per-provider limits (CC-1),
    /// priority then age, the platform's restrictions and each job's `next_attempt_at`.
    ///
    /// Clock jumps (fault matrix row 17): a clock set forward makes retries due earlier, which is
    /// harmless. A clock set back is detected when a waiting job was last changed after `now`, and
    /// that job is then due at once instead of waiting out the difference.
    pub fn plan(&self, env: &EngineEnv<'_>) -> Result<SchedulePlan, EngineError> {
        let now = env.clock.now_ms();
        let platform_blocked = env.platform.policy().suspend_reasons != 0;
        with_read(env.store, |r| {
            let mut jobs = r.active_jobs()?;
            jobs.sort_by(|a, b| {
                b.priority
                    .cmp(&a.priority)
                    .then(a.created_at.cmp(&b.created_at))
                    .then(a.job_id.as_bytes().cmp(&b.job_id.as_bytes()))
            });
            let mut running_total = 0usize;
            let mut running_by: HashMap<ProviderId, usize> = HashMap::new();
            let mut with_provider = Vec::new();
            for j in jobs {
                let p = Self::job_provider(r, &j)?;
                if j.exec == Exec::Running {
                    running_total += 1;
                    if let Some(p) = p {
                        *running_by.entry(p).or_default() += 1;
                    }
                }
                with_provider.push((j, p));
            }
            let mut plan = SchedulePlan::default();
            for (j, p) in with_provider {
                let settle = j.exec == Exec::Cancelling
                    || (j.exec == Exec::Runnable && j.reconciliation == Reconciliation::Required);
                let runnable = j.exec == Exec::Runnable
                    && j.phase == Phase::Queued
                    && matches!(
                        j.reconciliation,
                        Reconciliation::None | Reconciliation::Done
                    );
                if !(settle || runnable) {
                    continue;
                }
                if runnable && j.attempt >= j.max_attempts {
                    plan.exhausted.push(j.job_id);
                    continue;
                }
                if platform_blocked {
                    continue;
                }
                if runnable {
                    // A job last changed "in the future" means the clock was set back since: its
                    // `next_attempt_at` is from another timeline, so it is due now (one early
                    // attempt, never more than `max_attempts`) instead of waiting out the offset.
                    let clock_went_back = j.updated_at > now;
                    let due = j.next_attempt_at.is_none_or(|t| t <= now) || clock_went_back;
                    if !due {
                        continue;
                    }
                }
                if running_total + plan.run.len() + plan.settle.len() >= self.config.max_running {
                    continue;
                }
                if let Some(p) = p {
                    let started = plan
                        .run
                        .iter()
                        .chain(&plan.settle)
                        .filter(|id| {
                            r.get_job(**id)
                                .ok()
                                .flatten()
                                .and_then(|x| Self::job_provider(r, &x).ok().flatten())
                                == Some(p)
                        })
                        .count();
                    if running_by.get(&p).copied().unwrap_or(0) + started >= self.provider_cap(p) {
                        continue;
                    }
                }
                if settle {
                    plan.settle.push(j.job_id);
                } else {
                    plan.run.push(j.job_id);
                }
            }
            Ok(plan)
        })
    }

    /// Fails the jobs that used up their attempts (G-6). Returns how many.
    pub fn apply_exhausted(
        &self,
        env: &EngineEnv<'_>,
        ids: &[JobId],
    ) -> Result<usize, EngineError> {
        let mut n = 0;
        for id in ids {
            match transition(env, *id, JobEvent::Exhaust) {
                Ok(_) => {
                    self.abandon_intent(env, *id)?;
                    self.remove_replica_temp(env, *id);
                    n += 1;
                }
                Err(TransitionError::Illegal(_)) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(n)
    }

    pub(crate) fn lease(&self, env: &EngineEnv<'_>) -> Lease {
        Lease {
            id: self.config.instance_id.clone(),
            expires_at: env.clock.now_ms() + self.config.lease_ttl_ms,
        }
    }
}

/// Whether a job has reached an end state.
pub fn is_finished(j: &TransferJob) -> bool {
    j.lifecycle != Lifecycle::Active
}

/// Marks an importing asset as active once its upload completed.
pub(crate) fn activate_asset(r: &dyn Repos, asset: AssetId, now: Millis) -> Result<(), RepoError> {
    if let Some(mut a) = r
        .get_asset(asset)?
        .filter(|a| a.status == AssetStatus::Importing)
    {
        a.status = AssetStatus::Active;
        a.touch(now);
        r.update_asset(&a)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_caps_and_jitters_within_bounds() {
        let cfg = EngineConfig::new("t");
        // Without jitter spread (entropy 1000 gives zero) the delay doubles from 5 s to the 15 min cap.
        let flat: Vec<i64> = (1..=10).map(|a| backoff_ms(&cfg, a, 1000)).collect();
        assert_eq!(&flat[..4], &[5_000, 10_000, 20_000, 40_000]);
        assert_eq!(flat[9], 900_000, "capped");
        assert!(flat.windows(2).all(|w| w[0] <= w[1]), "never shrinks");
        // Jitter stays within +/- 20 percent for every entropy value.
        for attempt in 1..=10 {
            let base = backoff_ms(&cfg, attempt, 1000);
            for e in (0..2001).step_by(37).chain([0, 2000, u64::MAX]) {
                let d = backoff_ms(&cfg, attempt, e);
                assert!(
                    (base * 8 / 10..=base * 12 / 10).contains(&d),
                    "{attempt} {e} {d} {base}"
                );
            }
        }
        // Degenerate settings never panic or go negative.
        let mut odd = cfg.clone();
        odd.backoff_factor = 0;
        odd.backoff_base_ms = 0;
        assert!(backoff_ms(&odd, 1_000_000, 5) >= 0);
    }

    #[test]
    fn progress_cell_never_goes_backwards() {
        let c = ProgressCell::default();
        c.report(10, 100);
        c.report(5, 100);
        c.report(40, 90);
        assert_eq!((c.done(), c.total()), (40, 100));
    }
}
