//! The transfer engine, part 2: running one job (M3.3).
//!
//! Rules every path follows (INV-12, INV-22, INV-23, INV-32):
//! - the state machine of `pcs-domain` decides every state change, and each change is one short
//!   read-modify-write transaction;
//! - a provider call never happens inside a transaction;
//! - an upload writes its intent (the pending storage object and `IN_FLIGHT`) in one transaction
//!   before the provider call;
//! - an `Err` from `put` is definite (nothing was created), only `PutOutcome::Unknown` is not, and
//!   an unknown outcome is reconciled before anything is retried;
//! - a result that exists at the provider is always recorded, even if the job was cancelled or
//!   paused meanwhile, and nothing found at a provider is ever deleted automatically.
use super::*;
use pcs_domain::conflict::Conflict;
use pcs_domain::enums::{ConflictKind, ConflictState, EncryptionMode, RemoteOutcome, Verification};
use pcs_domain::storage::StorageObject;
use pcs_domain::ConflictId;

/// How one call to `run_job` ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    Completed,
    Failed {
        code: String,
    },
    Cancelled,
    /// A retry is scheduled for `at`.
    Retry {
        at: Millis,
    },
    Suspended,
    Paused,
    /// The outcome of an upload is unknown. The job waits for reconciliation.
    AwaitingReconciliation,
    /// Reconciliation finished and the job is runnable again (nothing was found at the provider).
    Reconciled,
    /// The job could not be started: it is finished, held elsewhere, or not runnable now.
    NotRunnable,
}

enum Action {
    Retry {
        code: &'static str,
        wait_ms: Option<u64>,
    },
    Permanent(&'static str),
    Suspend(SuspendReason),
    Cancelled,
}

fn classify(e: &ProviderError) -> Action {
    use ProviderError as P;
    match e {
        P::Retryable(_) => Action::Retry {
            code: "RETRYABLE",
            wait_ms: None,
        },
        P::Io(_) => Action::Retry {
            code: "IO",
            wait_ms: None,
        },
        P::RateLimited { wait_ms } => Action::Retry {
            code: "RATE_LIMITED",
            wait_ms: Some(*wait_ms),
        },
        P::InsufficientSpace { .. } => Action::Retry {
            code: "INSUFFICIENT_SPACE",
            wait_ms: None,
        },
        P::AuthRequired => Action::Suspend(SuspendReason::AuthRequired),
        P::Unavailable(_) => Action::Suspend(SuspendReason::ProviderDisabled),
        P::Cancelled => Action::Cancelled,
        P::NotFound => Action::Permanent("NOT_FOUND"),
        P::TooLarge { .. } => Action::Permanent("TOO_LARGE"),
        P::Collision(_) => Action::Permanent("COLLISION"),
        P::Unsupported(_) => Action::Permanent("UNSUPPORTED"),
        P::InvalidLocator(_) => Action::Permanent("INVALID_LOCATOR"),
        P::Permanent(_) | P::SimulatedCrash(_) => Action::Permanent("PERMANENT"),
    }
}

fn fp(ctx: &OpContext, name: &'static str) -> Result<(), EngineError> {
    ctx.failpoints
        .hit(name)
        .map_err(|c| EngineError::Crash(c.0))
}

struct Registered<'a> {
    engine: &'a Engine,
    id: JobId,
}
impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.engine.unregister(self.id);
    }
}

fn outcome_of(j: &TransferJob) -> RunOutcome {
    match j.lifecycle {
        Lifecycle::Completed => RunOutcome::Completed,
        Lifecycle::Failed => RunOutcome::Failed {
            code: j.error_code.clone().unwrap_or_else(|| "FAILED".into()),
        },
        Lifecycle::Cancelled => RunOutcome::Cancelled,
        Lifecycle::Active => match j.exec {
            Exec::Paused => RunOutcome::Paused,
            Exec::Suspended => RunOutcome::Suspended,
            Exec::Runnable if j.reconciliation == Reconciliation::Required => {
                RunOutcome::AwaitingReconciliation
            }
            Exec::Runnable if j.next_attempt_at.is_some() => RunOutcome::Retry {
                at: j.next_attempt_at.unwrap_or_default(),
            },
            _ => RunOutcome::NotRunnable,
        },
    }
}

pub(super) fn temp_of(target: &str) -> String {
    format!("{target}.pcs-part")
}

fn open_conflict(
    r: &dyn Repos,
    id: ConflictId,
    kind: ConflictKind,
    obj: &StorageObject,
    details: String,
    now: Millis,
) -> Result<(), RepoError> {
    let exists = r
        .open_conflicts()?
        .iter()
        .any(|c| c.kind == kind && c.storage_object_id == Some(obj.storage_object_id));
    if exists {
        return Ok(());
    }
    r.insert_conflict(&Conflict {
        conflict_id: id,
        asset_id: Some(obj.asset_id),
        storage_object_id: Some(obj.storage_object_id),
        provider_id: Some(obj.provider_id),
        kind,
        state: ConflictState::Open,
        detected_at: now,
        resolved_at: None,
        details,
    })
}

impl Engine {
    /// Runs one attempt of one job: starts it if it is runnable, or settles it if it awaits
    /// reconciliation or is being cancelled. `ctx.cancel` becomes the job's cancellation token.
    pub async fn run_job(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ctx: OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let outcome = self.run_job_inner(env, id, ctx).await?;
        self.abandon_intent(env, id)?;
        self.remove_replica_temp(env, id);
        Ok(outcome)
    }

    /// A replication's temporary file is removed as soon as its job has ended in any way (RE-4).
    /// Best effort: a file that cannot be removed now is removed by the next attempt's cleanup or
    /// is reported by the caller's own sweep of its temporary folder.
    pub(crate) fn remove_replica_temp(&self, env: &EngineEnv<'_>, id: JobId) {
        let Ok(j) = load_job(env, id) else { return };
        if j.operation == Operation::Upload && j.source_object_id.is_some() && is_finished(&j) {
            if let Some(t) = &j.target_path {
                let _ = env.files.remove_file(std::path::Path::new(t));
            }
        }
    }
    /// An upload that ended without ever creating its object leaves a pending storage object, the
    /// recorded intent. It is marked deleted so it is not mistaken for a copy in progress. A copy
    /// that exists (or may exist) at the provider is never touched here.
    pub(crate) fn abandon_intent(&self, env: &EngineEnv<'_>, id: JobId) -> Result<(), EngineError> {
        let j = load_job(env, id)?;
        let (true, Some(oid)) = (
            j.operation == Operation::Upload
                && matches!(j.lifecycle, Lifecycle::Failed | Lifecycle::Cancelled),
            j.target_object_id,
        ) else {
            return Ok(());
        };
        let now = env.clock.now_ms();
        with_write(env.store, |r| {
            if let Some(mut o) = r
                .get_object(oid)?
                .filter(|o| o.state == ObjectState::Pending)
            {
                o.mark_deleted(now);
                r.update_object(&o)?;
            }
            Ok::<_, EngineError>(())
        })
    }

    async fn run_job_inner(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ctx: OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let job = load_job(env, id)?;
        if job.lifecycle != Lifecycle::Active || self.is_running_here(id) {
            return Ok(RunOutcome::NotRunnable);
        }
        // One operation per storage object at a time, shared with the delete use cases (E-11). A
        // busy object leaves the job exactly as it was; the scheduler offers it again later.
        let _object_lock = match job.source_object_id.or(job.target_object_id) {
            Some(o) => match self.locks.try_lock(o.as_bytes()) {
                Some(g) => Some(g),
                None => return Ok(RunOutcome::NotRunnable),
            },
            None => None,
        };
        let progress = self.register(id, ctx.cancel.clone());
        let _registered = Registered { engine: self, id };
        if job.exec == Exec::Cancelling {
            return self.finish_cancel(env, id, ctx).await;
        }
        if job.reconciliation == Reconciliation::Required {
            return self.reconcile_core(env, id, ctx, &progress).await;
        }
        // The wall clock went back past a scheduled retry: the stored time is meaningless, so the
        // job becomes due now instead of waiting for a future that may never arrive.
        let now = env.clock.now_ms();
        if job.next_attempt_at.is_some_and(|t| t > now) && job.updated_at > now {
            with_write(env.store, |r| {
                let Some(mut j) = r.get_job(id)? else {
                    return Ok::<_, EngineError>(());
                };
                let before = state_text(&j);
                j.next_attempt_at = None;
                j.updated_at = now;
                r.update_job(&j)?;
                r.append_job_event(id, "ClockWentBack", &before, &state_text(&j), now)?;
                Ok(())
            })?;
        }
        let job = match transition(
            env,
            id,
            JobEvent::Schedule {
                lease: self.lease(env),
            },
        ) {
            Ok(j) => j,
            Err(TransitionError::Illegal(_)) => return Ok(RunOutcome::NotRunnable),
            Err(e) => return Err(e.into()),
        };
        let ctx = ctx.with_progress(progress.clone());
        match job.operation {
            Operation::Upload => self.upload(env, job, ctx, progress).await,
            Operation::Download => self.download(env, job, ctx, progress).await,
            Operation::Verify => self.verify_job(env, job, ctx, progress).await,
            Operation::DeleteRemote => self.permanent(env, id, "UNSUPPORTED_OPERATION", &ctx).await,
        }
    }

    /// Applies one event on behalf of the worker. If the job was paused, cancelled or suspended
    /// meanwhile, the event is refused and the job is settled instead: `Err(outcome)`.
    async fn advance(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ev: JobEvent,
        ctx: &OpContext,
    ) -> Result<Result<TransferJob, RunOutcome>, EngineError> {
        match transition(env, id, ev) {
            Ok(j) => Ok(Ok(j)),
            Err(TransitionError::Illegal(_)) => {
                Ok(Err(self.settle_preempted(env, id, ctx).await?))
            }
            Err(e) => Err(e.into()),
        }
    }

    async fn permanent(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        code: &'static str,
        ctx: &OpContext,
    ) -> Result<RunOutcome, EngineError> {
        match self
            .advance(env, id, JobEvent::PermanentError { code: code.into() }, ctx)
            .await?
        {
            Ok(j) => Ok(outcome_of(&j)),
            Err(o) => Ok(o),
        }
    }

    /// What to do when the worker finds its job changed by a control call.
    async fn settle_preempted(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ctx: &OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let j = load_job(env, id)?;
        if j.lifecycle == Lifecycle::Active && j.exec == Exec::Cancelling {
            return self.finish_cancel(env, id, ctx.clone()).await;
        }
        if j.lifecycle == Lifecycle::Active && j.operation == Operation::Download {
            if let Some(t) = &j.target_path {
                let _ = env.files.remove_file(std::path::Path::new(&temp_of(t)));
            }
        }
        Ok(outcome_of(&j))
    }

    /// Ends a cancellation: removes temporary files, reconciles an upload that might have created an
    /// object (G-5, anything found is kept), then finishes the job as cancelled.
    async fn finish_cancel(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ctx: OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let j = load_job(env, id)?;
        if j.lifecycle != Lifecycle::Active {
            return Ok(outcome_of(&j));
        }
        if let (Operation::Download, Some(t)) = (j.operation, &j.target_path) {
            let _ = env.files.remove_file(std::path::Path::new(&temp_of(t)));
        }
        if j.reconciliation == Reconciliation::Required {
            let cell = ProgressCell::default();
            if let RunOutcome::AwaitingReconciliation =
                self.reconcile_core(env, id, ctx, &Arc::new(cell)).await?
            {
                return Ok(RunOutcome::AwaitingReconciliation);
            }
        }
        match transition(env, id, JobEvent::CancelDone) {
            Ok(done) => Ok(outcome_of(&done)),
            Err(TransitionError::Illegal(_)) => Ok(outcome_of(&load_job(env, id)?)),
            Err(e) => Err(e.into()),
        }
    }

    /// Turns a provider error into the right job event. `in_flight`: the job was marked in flight.
    async fn on_provider_error(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        err: ProviderError,
        in_flight: bool,
        ctx: &OpContext,
    ) -> Result<RunOutcome, EngineError> {
        if let ProviderError::SimulatedCrash(p) = err {
            return Err(EngineError::Crash(p));
        }
        if in_flight {
            // By contract an `Err` from `put` created nothing, so the mark is cleared.
            if let Err(o) = self
                .advance(env, id, JobEvent::ProviderRejected, ctx)
                .await?
            {
                return Ok(o);
            }
        }
        let attempt = load_job(env, id)?.attempt;
        let now = env.clock.now_ms();
        let ev = match classify(&err) {
            Action::Cancelled => {
                let j = load_job(env, id)?;
                if j.exec == Exec::Running {
                    // Stopped by the host, not by a control call: hold the job until it is resumed.
                    JobEvent::Suspend(SuspendReason::AppBackgrounded)
                } else {
                    return self.settle_preempted(env, id, ctx).await;
                }
            }
            Action::Suspend(r) => JobEvent::Suspend(r),
            Action::Permanent(code) => JobEvent::PermanentError { code: code.into() },
            Action::Retry { code, wait_ms } => {
                let entropy =
                    u64::from_be_bytes(env.ids.new_id()[..8].try_into().unwrap_or([0; 8]));
                let delay = backoff_ms(&self.config, attempt, entropy);
                match wait_ms {
                    Some(w) => {
                        if let Some(p) = load_job(env, id)?.destination_provider_id {
                            self.reduce_cap(p);
                        }
                        let wait = i64::try_from(w).unwrap_or(i64::MAX / 4);
                        JobEvent::RateLimited {
                            retry_at: now.saturating_add(wait.max(delay)),
                        }
                    }
                    None => JobEvent::TransientError {
                        code: code.into(),
                        retry_at: now.saturating_add(delay),
                    },
                }
            }
        };
        match self.advance(env, id, ev, ctx).await? {
            Ok(j) => Ok(outcome_of(&j)),
            Err(o) => Ok(o),
        }
    }

    /// Records the result of a step and applies its events, in one transaction. `update` changes the
    /// storage object or opens conflicts and is committed even if the job was paused or cancelled
    /// meanwhile (a result that exists at the provider must never be lost). `Ok(None)`: the events
    /// were refused because the job is no longer running.
    fn commit_result(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        events: Vec<JobEvent>,
        progress: &ProgressCell,
        update: impl FnOnce(&dyn Repos, Millis) -> Result<(), TransitionError>,
    ) -> Result<Option<TransferJob>, EngineError> {
        let now = env.clock.now_ms();
        let r = with_write(
            env.store,
            |r| -> Result<Option<TransferJob>, TransitionError> {
                update(r, now)?;
                let mut last = None;
                for ev in events {
                    match transition_in(r, env.diag, id, ev, now) {
                        Ok(j) => last = Some(j),
                        Err(TransitionError::Illegal(_)) => return Ok(None),
                        Err(e) => return Err(e),
                    }
                }
                // Progress is written at step boundaries only, never per chunk.
                if let Some(mut j) = last.clone() {
                    let seen = progress.done().max(j.progress_bytes);
                    j.progress_bytes = if j.lifecycle == Lifecycle::Completed {
                        j.total_bytes.max(seen)
                    } else {
                        seen
                    };
                    r.update_job(&j)?;
                    last = Some(j);
                }
                Ok(last)
            },
        );
        Ok(r?)
    }

    fn provider_for(
        &self,
        env: &EngineEnv<'_>,
        id: ProviderId,
    ) -> Option<Arc<dyn StorageProvider>> {
        env.providers.provider(id)
    }

    // ------------------------------------------------------------------ upload

    async fn upload(
        &self,
        env: &EngineEnv<'_>,
        job: TransferJob,
        ctx: OpContext,
        progress: Arc<ProgressCell>,
    ) -> Result<RunOutcome, EngineError> {
        let id = job.job_id;
        let (Some(provider_id), Some(object_id), Some(source)) = (
            job.destination_provider_id,
            job.target_object_id,
            job.target_path.clone(),
        ) else {
            return self.permanent(env, id, "MALFORMED_JOB", &ctx).await;
        };
        let asset = with_read(env.store, |r| r.get_asset(job.asset_id))?;
        let (Some(asset), Some(provider)) = (asset, self.provider_for(env, provider_id)) else {
            // No such provider instance (or it is disabled): hold the job.
            return match self
                .advance(
                    env,
                    id,
                    JobEvent::Suspend(SuspendReason::ProviderDisabled),
                    &ctx,
                )
                .await?
            {
                Ok(j) => Ok(outcome_of(&j)),
                Err(o) => Ok(o),
            };
        };
        let Some(plain) = asset.plaintext_hash else {
            return self.permanent(env, id, "MALFORMED_JOB", &ctx).await;
        };
        let marker = format!("pcs-up-{}", hex(&id.as_bytes()));

        // After a reconciliation found the object, only the verification is left.
        if job.remote_outcome == RemoteOutcome::ConfirmedPresent {
            return match self.advance(env, id, JobEvent::SkipToVerify, &ctx).await? {
                Ok(_) => {
                    self.verify_upload(env, id, object_id, &asset, provider, ctx, progress)
                        .await
                }
                Err(o) => Ok(o),
            };
        }

        // Preflight: nothing is created and no byte moves before these checks pass.
        let caps = match provider.capabilities().await {
            Ok(c) => c,
            Err(e) => return self.on_provider_error(env, id, e, false, &ctx).await,
        };
        if !caps.put {
            return self.permanent(env, id, "UNSUPPORTED", &ctx).await;
        }
        // A replication has no source file yet: it is fetched below, after the cheap checks.
        let src_len = if job.source_object_id.is_some() {
            asset.size_bytes
        } else {
            match env.files.file_len(std::path::Path::new(&source)) {
                Ok(n) => n,
                Err(ProviderError::NotFound) => {
                    return self.permanent(env, id, "SOURCE_MISSING", &ctx).await
                }
                Err(e) => return self.on_provider_error(env, id, e, false, &ctx).await,
            }
        };
        if src_len != asset.size_bytes {
            return self.permanent(env, id, "SOURCE_CHANGED", &ctx).await;
        }
        if caps
            .max_object_size
            .is_some_and(|limit| asset.size_bytes > limit)
        {
            return self.permanent(env, id, "TOO_LARGE", &ctx).await;
        }
        if let Some(from) = job.source_object_id {
            if let Err(o) = self
                .fetch_replica_source(env, id, from, provider_id, &source, &ctx, &progress)
                .await?
            {
                return Ok(o);
            }
        }
        if let Err(o) = self.advance(env, id, JobEvent::PreflightOk, &ctx).await? {
            return Ok(o);
        }
        fp(&ctx, "eng.upload.after_preflight")?;

        // Intent: the pending object and the in-flight mark, in one transaction, before the call.
        let now = env.clock.now_ms();
        let intent = with_write(env.store, |r| -> Result<(), TransitionError> {
            match r.get_object(object_id)? {
                None => r.insert_object(&StorageObject::new_pending(
                    object_id,
                    asset.asset_id,
                    asset.version,
                    provider_id,
                    plain,
                    asset.size_bytes,
                    marker.clone(),
                    now,
                ))?,
                Some(o) if o.state == ObjectState::Pending => {}
                Some(_) => {
                    return Err(TransitionError::Illegal(
                        "the upload object is not pending".into(),
                    ))
                }
            }
            transition_in(r, env.diag, id, JobEvent::ProviderBegan, now)?;
            Ok(())
        });
        match intent {
            Ok(()) => {}
            Err(TransitionError::Illegal(_)) => return self.settle_preempted(env, id, &ctx).await,
            Err(e) => return Err(e.into()),
        }
        fp(&ctx, "eng.upload.after_intent")?;

        let put = provider
            .put(
                PutRequest {
                    object_id,
                    source_path: PathBuf::from(&source),
                    expected_size: asset.size_bytes,
                    marker,
                    hints: None,
                    resume: None,
                },
                ctx.clone(),
            )
            .await;
        match put {
            Err(e) => self.on_provider_error(env, id, e, true, &ctx).await,
            Ok(PutOutcome::Unknown) => {
                fp(&ctx, "eng.upload.after_provider")?;
                match self
                    .advance(env, id, JobEvent::OutcomeUnknown, &ctx)
                    .await?
                {
                    Ok(j) => Ok(outcome_of(&j)),
                    Err(o) => Ok(o),
                }
            }
            Ok(PutOutcome::Stored {
                locator,
                stored_size,
                payload_hash,
            }) => {
                fp(&ctx, "eng.upload.after_provider")?;
                let same = payload_hash == plain;
                let mut events = vec![JobEvent::ProviderStored];
                if !same {
                    events.push(JobEvent::VerifyMismatch {
                        code: "SOURCE_CHANGED".into(),
                    });
                }
                let conflict_id = ConflictId::from_bytes(env.ids.new_id());
                let done = self.commit_result(env, id, events, &progress, |r, now| {
                    let mut o = r
                        .get_object(object_id)?
                        .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                    if matches!(o.state, ObjectState::Pending | ObjectState::Unknown) {
                        o.mark_stored(locator.clone(), stored_size, payload_hash, now)
                            .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                    }
                    if !same {
                        o.record_verification(Verification::Failed, now)
                            .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                        open_conflict(
                            r,
                            conflict_id,
                            ConflictKind::RemoteHashMismatch,
                            &o,
                            "the source changed while it was being uploaded; the stored copy was kept and is marked failed".into(),
                            now,
                        )?;
                    }
                    r.update_object(&o)?;
                    Ok(())
                })?;
                fp(&ctx, "eng.upload.after_result")?;
                match done {
                    None => self.settle_preempted(env, id, &ctx).await,
                    Some(j) if !same => Ok(outcome_of(&j)),
                    Some(_) => {
                        self.verify_upload(env, id, object_id, &asset, provider, ctx, progress)
                            .await
                    }
                }
            }
        }
    }

    /// Replication: fetches the source copy into the job's temporary file and checks it against
    /// the recorded hash. `Ok(Err(outcome))`: the job ended or was held here. Nothing is deleted
    /// anywhere, a source that does not match is flagged with a conflict.
    #[allow(clippy::too_many_arguments)]
    async fn fetch_replica_source(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        from: StorageObjectId,
        destination: ProviderId,
        temp: &str,
        ctx: &OpContext,
        progress: &ProgressCell,
    ) -> Result<Result<(), RunOutcome>, EngineError> {
        let Some(obj) = with_read(env.store, |r| r.get_object(from))? else {
            return Ok(Err(self
                .permanent(env, id, "SOURCE_UNAVAILABLE", ctx)
                .await?));
        };
        // Checked at every attempt: the source may have been trashed or found damaged since.
        if obj.state != ObjectState::Present || obj.verification != Verification::VerifiedHash {
            let code = if obj.verification == Verification::Failed {
                "SOURCE_NOT_VERIFIED"
            } else {
                "SOURCE_UNAVAILABLE"
            };
            return Ok(Err(self.permanent(env, id, code, ctx).await?));
        }
        if obj.provider_id == destination || obj.encryption_mode != EncryptionMode::None {
            return Ok(Err(self.permanent(env, id, "UNSUPPORTED", ctx).await?));
        }
        let (Some(locator), Some(source_provider)) =
            (obj.locator.clone(), self.provider_for(env, obj.provider_id))
        else {
            return Ok(Err(
                match self
                    .advance(
                        env,
                        id,
                        JobEvent::Suspend(SuspendReason::ProviderDisabled),
                        ctx,
                    )
                    .await?
                {
                    Ok(j) => outcome_of(&j),
                    Err(o) => o,
                },
            ));
        };
        let temp_path = PathBuf::from(temp);
        // A file left by an earlier attempt is ours: start clean. Only the upload that follows
        // reports progress, so the figure never counts the same bytes twice.
        env.files
            .remove_file(&temp_path)
            .map_err(EngineError::Provider)?;
        let mut fetch_ctx = ctx.clone();
        fetch_ctx.progress = None;
        let got = source_provider
            .get(
                GetRequest {
                    locator: locator.clone(),
                    temp_path: temp_path.clone(),
                    resume: None,
                },
                fetch_ctx.clone(),
            )
            .await;
        let out = match got {
            Ok(o) => o,
            Err(e) => {
                let _ = env.files.remove_file(&temp_path);
                if matches!(e, ProviderError::NotFound) {
                    return Ok(Err(
                        match source_provider
                            .verify(locator, VerifyLevel::Size, fetch_ctx)
                            .await
                        {
                            Ok(_) => self.permanent(env, id, "TEMP_DIR_MISSING", ctx).await?,
                            Err(ProviderError::NotFound) => {
                                self.object_missing(env, id, &obj, progress, ctx).await?
                            }
                            Err(e2) => self.on_provider_error(env, id, e2, false, ctx).await?,
                        },
                    ));
                }
                return Ok(Err(self.on_provider_error(env, id, e, false, ctx).await?));
            }
        };
        let expected = obj.payload_hash.unwrap_or(obj.plaintext_hash);
        if out.payload_hash != expected || out.size != obj.size_bytes {
            let _ = env.files.remove_file(&temp_path);
            let (cid, oid) = (ConflictId::from_bytes(env.ids.new_id()), from);
            let done = self.commit_result(
                env,
                id,
                vec![JobEvent::PermanentError {
                    code: "SOURCE_HASH_MISMATCH".into(),
                }],
                progress,
                |r, now| {
                    let mut o = r
                        .get_object(oid)?
                        .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                    o.record_verification(Verification::Failed, now)
                        .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                    open_conflict(
                        r,
                        cid,
                        ConflictKind::RemoteHashMismatch,
                        &o,
                        "the copy being replicated does not match its recorded hash".into(),
                        now,
                    )?;
                    r.update_object(&o)?;
                    Ok(())
                },
            )?;
            return Ok(Err(match done {
                Some(j) => outcome_of(&j),
                None => self.settle_preempted(env, id, ctx).await?,
            }));
        }
        Ok(Ok(()))
    }
    /// Reads the stored copy back and compares its hash (INV-22). Only then is it `VERIFIED_HASH`.
    #[allow(clippy::too_many_arguments)]
    async fn verify_upload(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        object_id: StorageObjectId,
        asset: &FileAsset,
        provider: Arc<dyn StorageProvider>,
        ctx: OpContext,
        progress: Arc<ProgressCell>,
    ) -> Result<RunOutcome, EngineError> {
        let Some(plain) = asset.plaintext_hash else {
            return self.permanent(env, id, "MALFORMED_JOB", &ctx).await;
        };
        let obj = with_read(env.store, |r| r.get_object(object_id))?
            .ok_or(EngineError::NotFound("storage object"))?;
        let Some(locator) = obj.locator.clone() else {
            return self.permanent(env, id, "MALFORMED_JOB", &ctx).await;
        };
        let report = match provider
            .verify(locator, VerifyLevel::Hash, ctx.clone())
            .await
        {
            Ok(r) => r,
            Err(e) => return self.on_provider_error(env, id, e, false, &ctx).await,
        };
        let asset_id = asset.asset_id;
        let cid = ConflictId::from_bytes(env.ids.new_id());
        let (ev, kind): (JobEvent, u8) = if report.exists && report.payload_hash == Some(plain) {
            (JobEvent::VerifyOk, 0)
        } else if report.exists {
            (
                JobEvent::VerifyMismatch {
                    code: "HASH_MISMATCH".into(),
                },
                1,
            )
        } else {
            (
                JobEvent::VerifyMismatch {
                    code: "OBJECT_MISSING".into(),
                },
                2,
            )
        };
        let done = self.commit_result(env, id, vec![ev], &progress, |r, now| {
            let mut o = r
                .get_object(object_id)?
                .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
            match kind {
                0 => {
                    o.record_verification(Verification::VerifiedHash, now)
                        .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                    activate_asset(r, asset_id, now)?;
                }
                1 => {
                    o.record_verification(Verification::Failed, now)
                        .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                    open_conflict(
                        r,
                        cid,
                        ConflictKind::RemoteHashMismatch,
                        &o,
                        "the stored copy does not match the recorded hash".into(),
                        now,
                    )?;
                }
                _ => {
                    o.mark_missing(now);
                    open_conflict(
                        r,
                        cid,
                        ConflictKind::RemoteMissing,
                        &o,
                        "the stored copy was not found when it was verified".into(),
                        now,
                    )?;
                }
            }
            r.update_object(&o)?;
            Ok(())
        })?;
        match done {
            Some(j) => {
                if j.lifecycle == Lifecycle::Completed {
                    if let Some(p) = j.destination_provider_id {
                        self.recover_cap(p);
                    }
                }
                Ok(outcome_of(&j))
            }
            None => self.settle_preempted(env, id, &ctx).await,
        }
    }

    // ------------------------------------------------------------------ download

    async fn download(
        &self,
        env: &EngineEnv<'_>,
        job: TransferJob,
        ctx: OpContext,
        progress: Arc<ProgressCell>,
    ) -> Result<RunOutcome, EngineError> {
        let id = job.job_id;
        let (Some(object_id), Some(target)) = (job.source_object_id, job.target_path.clone())
        else {
            return self.permanent(env, id, "MALFORMED_JOB", &ctx).await;
        };
        let obj = with_read(env.store, |r| r.get_object(object_id))?
            .ok_or(EngineError::NotFound("storage object"))?;
        let Some(provider) = self.provider_for(env, obj.provider_id) else {
            return match self
                .advance(
                    env,
                    id,
                    JobEvent::Suspend(SuspendReason::ProviderDisabled),
                    &ctx,
                )
                .await?
            {
                Ok(j) => Ok(outcome_of(&j)),
                Err(o) => Ok(o),
            };
        };
        let (Some(locator), true) = (obj.locator.clone(), obj.is_valid_copy()) else {
            return self.permanent(env, id, "SOURCE_NOT_AVAILABLE", &ctx).await;
        };
        let target_path = PathBuf::from(&target);
        if env.files.file_len(&target_path).is_ok() {
            return self.target_exists(env, id, &obj, &ctx).await;
        }
        if let Err(o) = self.advance(env, id, JobEvent::PreflightOk, &ctx).await? {
            return Ok(o);
        }
        fp(&ctx, "eng.download.after_preflight")?;
        let temp = PathBuf::from(temp_of(&target));
        // A temporary file left by an earlier attempt is ours (INV-09): start clean.
        env.files
            .remove_file(&temp)
            .map_err(EngineError::Provider)?;
        let got = provider
            .get(
                GetRequest {
                    locator: locator.clone(),
                    temp_path: temp.clone(),
                    resume: None,
                },
                ctx.clone(),
            )
            .await;
        let out = match got {
            Ok(o) => o,
            Err(e) => {
                let _ = env.files.remove_file(&temp);
                if matches!(e, ProviderError::NotFound) {
                    // `NotFound` can mean the object is gone or that the local target directory
                    // is missing. Only the provider's own answer settles which.
                    return match provider
                        .verify(locator, VerifyLevel::Size, ctx.clone())
                        .await
                    {
                        Ok(_) => self.permanent(env, id, "TARGET_DIR_MISSING", &ctx).await,
                        Err(ProviderError::NotFound) => {
                            self.object_missing(env, id, &obj, &progress, &ctx).await
                        }
                        Err(e2) => self.on_provider_error(env, id, e2, false, &ctx).await,
                    };
                }
                return self.on_provider_error(env, id, e, false, &ctx).await;
            }
        };
        fp(&ctx, "eng.download.after_provider")?;
        if let Err(o) = self
            .advance(env, id, JobEvent::ProviderStored, &ctx)
            .await?
        {
            let _ = env.files.remove_file(&temp);
            return Ok(o);
        }
        let expected = obj.payload_hash.unwrap_or(obj.plaintext_hash);
        if out.payload_hash != expected || out.size != obj.size_bytes {
            let _ = env.files.remove_file(&temp);
            let cid = ConflictId::from_bytes(env.ids.new_id());
            let done = self.commit_result(
                env,
                id,
                vec![JobEvent::VerifyMismatch {
                    code: "HASH_MISMATCH".into(),
                }],
                &progress,
                |r, now| {
                    let mut o = r
                        .get_object(object_id)?
                        .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                    o.record_verification(Verification::Failed, now)
                        .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                    open_conflict(
                        r,
                        cid,
                        ConflictKind::RemoteHashMismatch,
                        &o,
                        "the downloaded bytes do not match the recorded hash".into(),
                        now,
                    )?;
                    r.update_object(&o)?;
                    Ok(())
                },
            )?;
            return match done {
                Some(j) => Ok(outcome_of(&j)),
                None => self.settle_preempted(env, id, &ctx).await,
            };
        }
        fp(&ctx, "eng.download.before_publish")?;
        // Publish without replacing anything (INV-09, decision E-7).
        match env.files.publish_no_replace(&temp, &target_path) {
            Ok(()) => {}
            Err(ProviderError::Collision(_)) => {
                let _ = env.files.remove_file(&temp);
                return self.target_exists(env, id, &obj, &ctx).await;
            }
            Err(ProviderError::NotFound) => {
                let _ = env.files.remove_file(&temp);
                return self.permanent(env, id, "TARGET_DIR_MISSING", &ctx).await;
            }
            Err(e) => {
                let _ = env.files.remove_file(&temp);
                return self.on_provider_error(env, id, e, false, &ctx).await;
            }
        }
        // The file is published but the job is not complete yet. A crash here is recovered by
        // `recover`, which adopts the published file if its size and hash are the expected ones.
        fp(&ctx, "eng.download.after_publish")?;
        let done = self.commit_result(env, id, vec![JobEvent::VerifyOk], &progress, |r, now| {
            let mut o = r
                .get_object(object_id)?
                .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
            // The bytes were hashed on the way out: a round trip (INV-22).
            o.record_verification(Verification::VerifiedHash, now)
                .map_err(|e| TransitionError::Illegal(e.to_string()))?;
            r.update_object(&o)?;
            Ok(())
        })?;
        match done {
            Some(j) => Ok(outcome_of(&j)),
            None => self.settle_preempted(env, id, &ctx).await,
        }
    }

    /// The download target exists: a conflict is recorded and the job fails. Nothing is replaced.
    async fn target_exists(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        obj: &StorageObject,
        ctx: &OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let cid = ConflictId::from_bytes(env.ids.new_id());
        let now = env.clock.now_ms();
        with_write(env.store, |r| {
            open_conflict(
                r,
                cid,
                ConflictKind::NameCollision,
                obj,
                "the download target already exists; it was not replaced".into(),
                now,
            )?;
            Ok::<_, EngineError>(())
        })?;
        self.permanent(env, id, "TARGET_EXISTS", ctx).await
    }

    /// The provider no longer has the copy: record it and fail the job. Nothing is deleted.
    async fn object_missing(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        obj: &StorageObject,
        progress: &ProgressCell,
        ctx: &OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let (cid, oid) = (
            ConflictId::from_bytes(env.ids.new_id()),
            obj.storage_object_id,
        );
        let done = self.commit_result(
            env,
            id,
            vec![JobEvent::PermanentError {
                code: "OBJECT_MISSING".into(),
            }],
            progress,
            |r, now| {
                let mut o = r
                    .get_object(oid)?
                    .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                o.mark_missing(now);
                open_conflict(
                    r,
                    cid,
                    ConflictKind::RemoteMissing,
                    &o,
                    "the copy was not found at its provider".into(),
                    now,
                )?;
                r.update_object(&o)?;
                Ok(())
            },
        )?;
        match done {
            Some(j) => Ok(outcome_of(&j)),
            None => self.settle_preempted(env, id, ctx).await,
        }
    }

    // ------------------------------------------------------------------ verify job

    async fn verify_job(
        &self,
        env: &EngineEnv<'_>,
        job: TransferJob,
        ctx: OpContext,
        progress: Arc<ProgressCell>,
    ) -> Result<RunOutcome, EngineError> {
        let id = job.job_id;
        fp(&ctx, "eng.verify.after_start")?;
        let Some(object_id) = job.source_object_id else {
            return self.permanent(env, id, "MALFORMED_JOB", &ctx).await;
        };
        let obj = with_read(env.store, |r| r.get_object(object_id))?
            .ok_or(EngineError::NotFound("storage object"))?;
        let Some(provider) = self.provider_for(env, obj.provider_id) else {
            return match self
                .advance(
                    env,
                    id,
                    JobEvent::Suspend(SuspendReason::ProviderDisabled),
                    &ctx,
                )
                .await?
            {
                Ok(j) => Ok(outcome_of(&j)),
                Err(o) => Ok(o),
            };
        };
        let (Some(locator), ObjectState::Present) = (obj.locator.clone(), obj.state) else {
            return self.permanent(env, id, "SOURCE_NOT_AVAILABLE", &ctx).await;
        };
        if let Err(o) = self.advance(env, id, JobEvent::PreflightOk, &ctx).await? {
            return Ok(o);
        }
        let report = match provider
            .verify(locator, VerifyLevel::Hash, ctx.clone())
            .await
        {
            Ok(r) => r,
            Err(e) => return self.on_provider_error(env, id, e, false, &ctx).await,
        };
        let expected = obj.payload_hash.unwrap_or(obj.plaintext_hash);
        let cid = ConflictId::from_bytes(env.ids.new_id());
        let (kind, last): (u8, JobEvent) = if report.exists && report.payload_hash == Some(expected)
        {
            (0, JobEvent::VerifyOk)
        } else if report.exists {
            (
                1,
                JobEvent::VerifyMismatch {
                    code: "HASH_MISMATCH".into(),
                },
            )
        } else {
            (
                2,
                JobEvent::VerifyMismatch {
                    code: "OBJECT_MISSING".into(),
                },
            )
        };
        let done = self.commit_result(
            env,
            id,
            vec![JobEvent::ProviderStored, last],
            &progress,
            |r, now| {
                let mut o = r
                    .get_object(object_id)?
                    .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                match kind {
                    0 => o
                        .record_verification(Verification::VerifiedHash, now)
                        .map_err(|e| TransitionError::Illegal(e.to_string()))?,
                    1 => {
                        o.record_verification(Verification::Failed, now)
                            .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                        open_conflict(
                            r,
                            cid,
                            ConflictKind::RemoteHashMismatch,
                            &o,
                            "the stored copy does not match the recorded hash".into(),
                            now,
                        )?;
                    }
                    _ => {
                        o.mark_missing(now);
                        open_conflict(
                            r,
                            cid,
                            ConflictKind::RemoteMissing,
                            &o,
                            "the stored copy was not found when it was verified".into(),
                            now,
                        )?;
                    }
                }
                r.update_object(&o)?;
                Ok(())
            },
        )?;
        match done {
            Some(j) => Ok(outcome_of(&j)),
            None => self.settle_preempted(env, id, &ctx).await,
        }
    }

    // ------------------------------------------------------------------ reconciliation

    /// Reconcile-before-retry (G-1): asks the provider what it holds for the upload's marker.
    /// Found: the object is adopted. Absent: the job becomes runnable and will reuse the marker.
    /// More than one: a conflict is opened and nothing is deleted. A job that is being cancelled
    /// keeps whatever is found and then ends as cancelled (G-5).
    pub async fn reconcile(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ctx: OpContext,
    ) -> Result<RunOutcome, EngineError> {
        let job = load_job(env, id)?;
        let (Some(provider_id), Some(object_id)) =
            (job.destination_provider_id, job.target_object_id)
        else {
            return Ok(RunOutcome::NotRunnable);
        };
        let _ = (provider_id, object_id);
        if job.operation != Operation::Upload
            || job.reconciliation != Reconciliation::Required
            || self.is_running_here(id)
        {
            return Ok(RunOutcome::NotRunnable);
        }
        let progress = self.register(id, ctx.cancel.clone());
        let _registered = Registered { engine: self, id };
        self.reconcile_core(env, id, ctx, &progress).await
    }

    /// The body of a reconciliation. The caller has registered the job and holds the object lock.
    async fn reconcile_core(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        ctx: OpContext,
        progress: &Arc<ProgressCell>,
    ) -> Result<RunOutcome, EngineError> {
        let job = load_job(env, id)?;
        let (Some(provider_id), Some(object_id)) =
            (job.destination_provider_id, job.target_object_id)
        else {
            return Ok(RunOutcome::NotRunnable);
        };
        if job.operation != Operation::Upload || job.reconciliation != Reconciliation::Required {
            return Ok(RunOutcome::NotRunnable);
        }
        let Some(provider) = self.provider_for(env, provider_id) else {
            return Ok(RunOutcome::AwaitingReconciliation);
        };
        let started = match transition(
            env,
            id,
            JobEvent::ReconcileStart {
                lease: self.lease(env),
            },
        ) {
            Ok(j) => j,
            Err(TransitionError::Illegal(_)) => return Ok(RunOutcome::NotRunnable),
            Err(e) => return Err(e.into()),
        };
        let cancelling = started.exec == Exec::Cancelling;
        fp(&ctx, "eng.reconcile.after_start")?;
        let obj = with_read(env.store, |r| r.get_object(object_id))?
            .ok_or(EngineError::NotFound("storage object"))?;
        let asset = with_read(env.store, |r| r.get_asset(job.asset_id))?
            .ok_or(EngineError::NotFound("asset"))?;
        let plain = asset.plaintext_hash;

        // The lookup that ends a cancellation must not be stopped by the cancellation itself.
        let ctx = if cancelling {
            ctx.with_cancel(pcs_ports::CancelToken::new())
        } else {
            ctx
        };
        let found = match provider
            .find_by_marker(obj.intent_marker.clone(), ctx.clone())
            .await
        {
            Ok(f) => f,
            Err(ProviderError::SimulatedCrash(p)) => return Err(EngineError::Crash(p)),
            Err(_) => return self.reconcile_unavailable(env, id, cancelling).await,
        };
        let cid = ConflictId::from_bytes(env.ids.new_id());
        let orphan_id = ConflictId::from_bytes(env.ids.new_id());
        match found.len() {
            0 => {
                // Absent. The object stays pending and the next attempt reuses the same marker.
                match transition(env, id, JobEvent::ReconcileAbsent) {
                    Ok(_) => Ok(RunOutcome::Reconciled),
                    Err(TransitionError::Illegal(_)) => Ok(outcome_of(&load_job(env, id)?)),
                    Err(e) => Err(e.into()),
                }
            }
            1 => {
                let meta = &found[0];
                let report = match provider
                    .verify(meta.locator.clone(), VerifyLevel::Hash, ctx.clone())
                    .await
                {
                    Ok(r) => r,
                    Err(ProviderError::SimulatedCrash(p)) => return Err(EngineError::Crash(p)),
                    Err(_) => return self.reconcile_unavailable(env, id, cancelling).await,
                };
                let hash = report.payload_hash;
                let same = hash.is_some() && hash == plain;
                let asset_id = asset.asset_id;
                let mut events = vec![JobEvent::ReconcileFound];
                if !cancelling {
                    events.push(if same {
                        JobEvent::VerifyOk
                    } else {
                        JobEvent::VerifyMismatch {
                            code: "HASH_MISMATCH".into(),
                        }
                    });
                }
                let (loc, size) = (meta.locator.clone(), meta.size);
                let done = self.commit_result(env, id, events, progress, |r, now| {
                    let mut o = r
                        .get_object(object_id)?
                        .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                    if let (true, Some(h)) = (matches!(o.state, ObjectState::Pending | ObjectState::Unknown), hash) {
                        o.mark_stored(loc, size, h, now)
                            .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                    }
                    if o.state == ObjectState::Present {
                        if same {
                            o.record_verification(Verification::VerifiedHash, now)
                                .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                            activate_asset(r, asset_id, now)?;
                        } else {
                            o.record_verification(Verification::Failed, now)
                                .map_err(|e| TransitionError::Illegal(e.to_string()))?;
                            open_conflict(r, cid, ConflictKind::RemoteHashMismatch, &o, "the object found by its marker does not match the recorded hash".into(), now)?;
                        }
                    }
                    if cancelling {
                        open_conflict(r, orphan_id, ConflictKind::OrphanRemote, &o, "an upload finished before its cancellation took effect; the stored copy was kept, nothing was deleted".into(), now)?;
                    }
                    r.update_object(&o)?;
                    Ok(())
                })?;
                match done {
                    Some(j) if cancelling => {
                        let _ = j;
                        Ok(RunOutcome::Reconciled)
                    }
                    Some(j) => Ok(outcome_of(&j)),
                    None => Ok(outcome_of(&load_job(env, id)?)),
                }
            }
            _ => {
                let done = self.commit_result(env, id, vec![JobEvent::ReconcileDuplicate], progress, |r, now| {
                    let mut o = r
                        .get_object(object_id)?
                        .ok_or_else(|| TransitionError::Illegal("object vanished".into()))?;
                    o.mark_unknown(now);
                    open_conflict(r, cid, ConflictKind::RemoteDuplicate, &o, "several provider objects carry this upload's marker; nothing was deleted".into(), now)?;
                    r.update_object(&o)?;
                    Ok(())
                })?;
                match done {
                    Some(j) if cancelling => {
                        let _ = j;
                        Ok(RunOutcome::Reconciled)
                    }
                    Some(j) => Ok(outcome_of(&j)),
                    None => Ok(outcome_of(&load_job(env, id)?)),
                }
            }
        }
    }

    /// The provider could not answer a reconciliation lookup. The job keeps waiting.
    async fn reconcile_unavailable(
        &self,
        env: &EngineEnv<'_>,
        id: JobId,
        cancelling: bool,
    ) -> Result<RunOutcome, EngineError> {
        if !cancelling {
            // Back to "waiting for reconciliation", suspended until the network is back.
            let _ = transition(env, id, JobEvent::ConnectionLost);
        }
        Ok(RunOutcome::AwaitingReconciliation)
    }
}
