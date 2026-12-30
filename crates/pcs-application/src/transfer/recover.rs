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
    /// Providers whose interrupted trash, restore or purge was settled (startup only).
    pub providers_settled: usize,
    /// Providers that could not be settled this time (unavailable). Try again later.
    pub providers_failed: usize,
}

impl Engine {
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
            let recovered =
                with_write(env.store, |r| -> Result<Option<TransferJob>, EngineError> {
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
                    Ok(Some(n))
                })?;
            let Some(n) = recovered else {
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
