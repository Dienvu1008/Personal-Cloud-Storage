//! Startup recovery of transfer jobs (M3.4, ADR-0011 "Startup recovery").
//!
//! Recovery never talks to a provider for a job. It only moves each job to the state the ADR
//! prescribes, and the reconciliation that follows is an ordinary `settle` job of the scheduler.
//! So a crash during recovery is harmless: running it again gives the same result.
use super::run::temp_of;
use super::*;
use crate::delete::DeleteDeps;
use crate::physical::recover_physical_removals;

/// When recovery runs. The lease rule differs (decision E-5).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryMode {
    /// The process just started. Leases are per engine instance and no other instance can be alive
    /// in this database, so every lease that this engine does not run itself is stale.
    Startup,
    /// The process has been running. Only a lease that expired is stale. A live lease is never
    /// taken.
    Periodic,
}

/// What a recovery pass did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    /// Jobs whose dead worker was replaced.
    pub jobs_recovered: usize,
    /// Of those, uploads that must now be reconciled before any retry (G-1).
    pub reconcile_required: usize,
    /// Partial download files removed.
    pub partial_files_removed: usize,
    /// Downloads whose file had been published before the crash: the file was verified against the
    /// expected size and hash and the job was completed.
    pub downloads_adopted: usize,
    /// Providers whose interrupted trash, restore or purge was settled (startup only).
    pub providers_settled: usize,
    /// Providers that could not be settled this time (unavailable). Try again later.
    pub providers_failed: usize,
}

impl Engine {
    /// Completes a recovered download whose target already holds the expected content. The size and
    /// the SHA-256 of the file at the target are compared with the recorded ones. Anything else
    /// (absent, other size, other bytes, not a regular file) returns `false` and changes nothing:
    /// the job then runs again and an occupied target becomes a conflict, never an overwrite.
    async fn adopt_published(
        &self,
        env: &EngineEnv<'_>,
        job: &TransferJob,
        ctx: OpContext,
    ) -> Result<bool, EngineError> {
        let (Some(oid), Some(target)) = (job.source_object_id, job.target_path.clone()) else {
            return Ok(false);
        };
        let Some(obj) = with_read(env.store, |r| r.get_object(oid))? else {
            return Ok(false);
        };
        let Some(_lock) = self.locks.try_lock(oid.as_bytes()) else {
            return Ok(false);
        };
        let path = std::path::PathBuf::from(target);
        match env.files.file_len(&path) {
            Ok(n) if n == obj.size_bytes => {}
            _ => return Ok(false),
        }
        let Ok(digest) = env.files.hash_file(path, ctx).await else {
            return Ok(false);
        };
        let expected = obj.payload_hash.unwrap_or(obj.plaintext_hash);
        if digest.size != obj.size_bytes || digest.hash != expected {
            return Ok(false);
        }
        match transition(env, job.job_id, JobEvent::AdoptPublished) {
            Ok(_) => Ok(true),
            Err(TransitionError::Illegal(_)) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Brings every job that lost its worker to a state the scheduler can continue from, and (at
    /// startup) settles interrupted physical removals. Safe to repeat.
    pub async fn recover(
        &self,
        env: &EngineEnv<'_>,
        mode: RecoveryMode,
        ctx: OpContext,
    ) -> Result<RecoveryReport, EngineError> {
        let mut report = RecoveryReport::default();
        let now = env.clock.now_ms();
        let jobs = with_read(env.store, |r| r.active_jobs())?;
        for j in jobs {
            let Some(lease) = j.lease.clone() else {
                continue;
            };
            let worker_state = matches!(j.exec, Exec::Running | Exec::Cancelling);
            if !worker_state || self.is_running_here(j.job_id) {
                continue;
            }
            let stale = match mode {
                RecoveryMode::Startup => true,
                RecoveryMode::Periodic => lease.expires_at <= now,
            };
            if !stale {
                continue;
            }
            // The domain rule asks for an expired lease. At startup the lease is stale by
            // definition, so the event is applied at the later of now and its expiry, and the
            // stored times are put back to the real clock.
            let at = now.max(lease.expires_at);
            let recovered = with_write(
                env.store,
                |r| -> Result<Option<(TransferJob, Phase)>, EngineError> {
                    let Some(cur) = r.get_job(j.job_id)? else {
                        return Ok(None);
                    };
                    if cur.lease.as_ref() != Some(&lease) {
                        return Ok(None); // changed since the listing
                    }
                    let before = state_text(&cur);
                    let mut n = match cur.apply(JobEvent::RecoverStaleLease, at) {
                        Ok(n) => n,
                        Err(_) => return Ok(None),
                    };
                    n.updated_at = now;
                    r.update_job(&n)?;
                    r.append_job_event(
                        j.job_id,
                        "RecoverStaleLease",
                        &before,
                        &state_text(&n),
                        now,
                    )?;
                    Ok(Some((n, cur.phase)))
                },
            )?;
            let Some((n, phase_at_crash)) = recovered else {
                continue;
            };
            report.jobs_recovered += 1;
            if n.reconciliation == Reconciliation::Required {
                report.reconcile_required += 1;
            }
            if n.operation == Operation::Download {
                if let Some(t) = &n.target_path {
                    if env
                        .files
                        .file_len(std::path::Path::new(&temp_of(t)))
                        .is_ok()
                    {
                        let _ = env.files.remove_file(std::path::Path::new(&temp_of(t)));
                        report.partial_files_removed += 1;
                    }
                }
                // The crash may have come after the file was published and before the job was
                // completed (H-2). Only a job that had reached `Verifying` can have published.
                if phase_at_crash == Phase::Verifying
                    && self.adopt_published(env, &n, ctx.clone()).await?
                {
                    report.downloads_adopted += 1;
                }
            }
            env.diag.emit(
                DiagEvent::new(Level::Info, "job.recovered")
                    .with("job", DiagValue::Id(id16(j.job_id)))
                    .with(
                        "reconcile",
                        DiagValue::Code(if n.reconciliation == Reconciliation::Required {
                            "required"
                        } else {
                            "no"
                        }),
                    ),
            );
        }
        if mode == RecoveryMode::Startup {
            let providers = with_read(env.store, |r| r.list_providers())?;
            let deps = DeleteDeps {
                store: env.store,
                clock: env.clock,
                ids: env.ids,
                providers: env.providers,
                locks: &self.locks,
            };
            for p in providers {
                match recover_physical_removals(&deps, p.provider_id, ctx.clone()).await {
                    Ok(_) => report.providers_settled += 1,
                    Err(_) => report.providers_failed += 1,
                }
            }
        }
        Ok(report)
    }
}
