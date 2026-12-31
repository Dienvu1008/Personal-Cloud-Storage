//! Transfer job state model (ADR-0011): separate dimensions plus guards, one pure transition function.
//! `TransferJob::apply` never mutates: it returns the next job or an `IllegalTransition`.
use crate::enums::*;
use crate::{AssetId, DomainError, JobId, Millis, ProviderId, StorageObjectId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SuspendReason {
    AppBackgrounded = 1,
    NetworkLost = 2,
    NetworkPolicy = 4,
    AuthRequired = 8,
    OsTimeLimit = 16,
    PowerSave = 32,
    StorageUnavailable = 64,
    ProviderDisabled = 128,
}
impl SuspendReason {
    pub fn bit(self) -> u32 {
        self as u32
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub id: String,
    pub expires_at: Millis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferJob {
    pub job_id: JobId,
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub operation: Operation,
    pub source_object_id: Option<StorageObjectId>,
    pub destination_provider_id: Option<ProviderId>,
    pub target_object_id: Option<StorageObjectId>,
    /// Download destination (export path). Empty for uploads.
    pub target_path: Option<String>,
    pub idempotency_key: String,
    pub retry_of: Option<JobId>,
    pub lifecycle: Lifecycle,
    pub phase: Phase,
    pub exec: Exec,
    pub suspend_reasons: u32,
    pub failure: FailureClass,
    pub error_code: Option<String>,
    pub attempt: u32,
    pub max_attempts: u32,
    pub next_attempt_at: Option<Millis>,
    pub remote_outcome: RemoteOutcome,
    pub reconciliation: Reconciliation,
    pub priority: i32,
    pub progress_bytes: u64,
    pub total_bytes: u64,
    pub lease: Option<Lease>,
    pub created_at: Millis,
    pub updated_at: Millis,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobEvent {
    Schedule {
        lease: Lease,
    },
    PreflightOk,
    SkipToVerify,
    PermanentError {
        code: String,
    },
    ProviderBegan,
    ProviderStored,
    VerifyOk,
    VerifyMismatch {
        code: String,
    },
    TransientError {
        code: String,
        retry_at: Millis,
    },
    RateLimited {
        retry_at: Millis,
    },
    ConnectionLost,
    Suspend(SuspendReason),
    Resume(SuspendReason),
    UserPause,
    UserResume,
    UserCancel,
    CancelDone,
    Exhaust,
    RecoverStaleLease,
    ReconcileStart {
        lease: Lease,
    },
    ReconcileFound,
    ReconcileAbsent,
    ReconcileDuplicate,
    /// The provider call ended with a definite error: by contract an `Err` from `put` means nothing
    /// was created, so the in-flight mark is cleared and the usual error events apply (M3.3).
    ProviderRejected,
    /// The provider answered `PutOutcome::Unknown`: the call may have created the object. The job
    /// waits for reconciliation and cannot be retried before it is done (G-1) (M3.3).
    OutcomeUnknown,
    /// Recovery found that an interrupted download had already published a file whose size and hash
    /// are the expected ones: the job is complete (M3.7, H-2). Only for a queued download.
    AdoptPublished,
}

pub fn idempotency_key(op: Operation, asset: AssetId, version: u32, other: &str) -> String {
    format!("{}:{}:{}:{}", op.as_str(), asset, version, other)
}

impl TransferJob {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        job_id: JobId,
        operation: Operation,
        asset: AssetId,
        version: u32,
        provider: Option<ProviderId>,
        source: Option<StorageObjectId>,
        target_object: Option<StorageObjectId>,
        target_path: Option<String>,
        key: String,
        total_bytes: u64,
        max_attempts: u32,
        now: Millis,
    ) -> Self {
        Self {
            job_id,
            asset_id: asset,
            asset_version: version,
            operation,
            source_object_id: source,
            destination_provider_id: provider,
            target_object_id: target_object,
            target_path,
            idempotency_key: key,
            retry_of: None,
            lifecycle: Lifecycle::Active,
            phase: Phase::Queued,
            exec: Exec::Runnable,
            suspend_reasons: 0,
            failure: FailureClass::None,
            error_code: None,
            attempt: 0,
            max_attempts,
            next_attempt_at: None,
            remote_outcome: RemoteOutcome::NotStarted,
            reconciliation: Reconciliation::None,
            priority: 0,
            progress_bytes: 0,
            total_bytes,
            lease: None,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn is_upload(&self) -> bool {
        self.operation == Operation::Upload
    }
    pub fn is_terminal(&self) -> bool {
        self.lifecycle != Lifecycle::Active
    }
    fn in_flight_upload(&self) -> bool {
        self.is_upload() && self.remote_outcome == RemoteOutcome::InFlight
    }

    /// Validity predicate over the combination of dimensions (ADR-0011 guards).
    pub fn validate(&self) -> Result<(), DomainError> {
        let bad = |m: &str| {
            Err(DomainError::IllegalTransition(format!(
                "invalid job state: {m}"
            )))
        };
        match self.lifecycle {
            Lifecycle::Active => {
                if !matches!(
                    self.failure,
                    FailureClass::None | FailureClass::Retryable | FailureClass::RateLimited
                ) {
                    return bad("active job with terminal failure class");
                }
                if self.exec == Exec::Running && self.lease.is_none() {
                    return bad("running without a lease");
                }
                if self.exec == Exec::Suspended && self.suspend_reasons == 0 {
                    return bad("suspended without a reason");
                }
                if self.exec != Exec::Suspended && self.suspend_reasons != 0 {
                    return bad("suspend reasons while not suspended");
                }
                if self.in_flight_upload()
                    && self.exec != Exec::Running
                    && !matches!(
                        self.reconciliation,
                        Reconciliation::Required | Reconciliation::Running
                    )
                {
                    return bad("in-flight upload that is not running must be awaiting reconciliation (G-1)");
                }
                if self.reconciliation == Reconciliation::Running
                    && !matches!(self.exec, Exec::Running | Exec::Cancelling)
                {
                    return bad("reconciliation running without a worker");
                }
                if self.phase == Phase::Verifying
                    && self.is_upload()
                    && self.remote_outcome != RemoteOutcome::ConfirmedPresent
                {
                    return bad("verifying an upload that is not confirmed present");
                }
            }
            Lifecycle::Completed => {
                if self.failure != FailureClass::None {
                    return bad("completed with a failure class");
                }
                if self.is_upload() && self.remote_outcome != RemoteOutcome::ConfirmedPresent {
                    return bad("completed upload not confirmed present (G-2)");
                }
            }
            Lifecycle::Failed => {
                if !matches!(
                    self.failure,
                    FailureClass::Permanent | FailureClass::Exhausted
                ) {
                    return bad("failed without a permanent class");
                }
                if self.in_flight_upload() {
                    return bad("failed while the remote outcome is unknown (G-4)");
                }
            }
            Lifecycle::Cancelled => {
                if self.in_flight_upload() {
                    return bad("cancelled while the remote outcome is unknown (G-5)");
                }
            }
        }
        if self.is_terminal()
            && matches!(
                self.reconciliation,
                Reconciliation::Required | Reconciliation::Running
            )
        {
            return bad("terminal job with pending reconciliation");
        }
        if self.is_terminal() && self.lease.is_some() {
            return bad("terminal job holding a lease");
        }
        Ok(())
    }

    fn illegal<T>(&self, ev: &JobEvent) -> Result<T, DomainError> {
        Err(DomainError::IllegalTransition(format!(
            "{:?} not allowed in {:?}/{:?}/{:?} outcome={:?} recon={:?}",
            ev, self.lifecycle, self.phase, self.exec, self.remote_outcome, self.reconciliation
        )))
    }

    /// The single transition function. Returns the next state or an error. Never mutates `self`.
    pub fn apply(&self, ev: JobEvent, now: Millis) -> Result<TransferJob, DomainError> {
        use JobEvent as E;
        let active = self.lifecycle == Lifecycle::Active;
        let running = active && self.exec == Exec::Running;
        let mut j = self.clone();
        match &ev {
            E::Schedule { lease } => {
                let ok = active
                    && self.phase == Phase::Queued
                    && self.exec == Exec::Runnable
                    && matches!(
                        self.reconciliation,
                        Reconciliation::None | Reconciliation::Done
                    )
                    && !self.in_flight_upload()
                    && self.next_attempt_at.is_none_or(|t| t <= now)
                    && self.attempt < self.max_attempts;
                if !ok {
                    return self.illegal(&ev);
                }
                j.exec = Exec::Running;
                j.phase = Phase::Preparing;
                j.attempt += 1;
                j.lease = Some(lease.clone());
                j.next_attempt_at = None;
            }
            E::Exhaust => {
                if !(active
                    && self.exec == Exec::Runnable
                    && self.phase == Phase::Queued
                    && self.attempt >= self.max_attempts)
                {
                    return self.illegal(&ev);
                }
                j.lifecycle = Lifecycle::Failed;
                j.failure = FailureClass::Exhausted;
                j.error_code
                    .get_or_insert_with(|| "ATTEMPTS_EXHAUSTED".into());
            }
            E::PreflightOk => {
                if !(running && self.phase == Phase::Preparing) {
                    return self.illegal(&ev);
                }
                j.phase = Phase::Transferring;
            }
            E::SkipToVerify => {
                if !(running
                    && self.phase == Phase::Preparing
                    && self.is_upload()
                    && self.remote_outcome == RemoteOutcome::ConfirmedPresent)
                {
                    return self.illegal(&ev);
                }
                j.phase = Phase::Verifying;
            }
            E::PermanentError { code } => {
                if !(running && !self.in_flight_upload()) {
                    return self.illegal(&ev);
                }
                j.lifecycle = Lifecycle::Failed;
                j.failure = FailureClass::Permanent;
                j.error_code = Some(code.clone());
                j.exec = Exec::Runnable;
                j.lease = None;
            }
            E::ProviderBegan => {
                if !(running
                    && self.phase == Phase::Transferring
                    && self.is_upload()
                    && matches!(
                        self.remote_outcome,
                        RemoteOutcome::NotStarted | RemoteOutcome::ConfirmedAbsent
                    ))
                {
                    return self.illegal(&ev);
                }
                j.remote_outcome = RemoteOutcome::InFlight;
                j.reconciliation = Reconciliation::None;
            }
            E::ProviderStored => {
                if !(running && self.phase == Phase::Transferring) {
                    return self.illegal(&ev);
                }
                if self.is_upload() {
                    if self.remote_outcome != RemoteOutcome::InFlight {
                        return self.illegal(&ev);
                    }
                    j.remote_outcome = RemoteOutcome::ConfirmedPresent;
                }
                j.phase = Phase::Verifying;
            }
            E::VerifyOk => {
                if !(running && self.phase == Phase::Verifying) {
                    return self.illegal(&ev);
                }
                j.lifecycle = Lifecycle::Completed;
                j.failure = FailureClass::None;
                j.exec = Exec::Runnable;
                j.lease = None;
                j.error_code = None;
            }
            E::VerifyMismatch { code } => {
                if !(running && self.phase == Phase::Verifying) {
                    return self.illegal(&ev);
                }
                j.lifecycle = Lifecycle::Failed;
                j.failure = FailureClass::Permanent;
                j.error_code = Some(code.clone());
                j.exec = Exec::Runnable;
                j.lease = None;
            }
            E::TransientError { .. } | E::RateLimited { .. } => {
                if !(running && !self.in_flight_upload()) {
                    return self.illegal(&ev);
                }
                let (code, retry_at, class) = match &ev {
                    E::TransientError { code, retry_at } => {
                        (code.clone(), *retry_at, FailureClass::Retryable)
                    }
                    E::RateLimited { retry_at } => (
                        "RATE_LIMITED".to_string(),
                        *retry_at,
                        FailureClass::RateLimited,
                    ),
                    _ => return self.illegal(&ev),
                };
                j.error_code = Some(code);
                j.exec = Exec::Runnable;
                j.lease = None;
                j.phase = Phase::Queued;
                if self.attempt >= self.max_attempts {
                    j.lifecycle = Lifecycle::Failed;
                    j.failure = FailureClass::Exhausted;
                } else {
                    j.failure = class;
                    j.next_attempt_at = Some(retry_at);
                }
            }
            E::ConnectionLost => {
                if !running {
                    return self.illegal(&ev);
                }
                j.phase = Phase::Queued;
                j.exec = Exec::Suspended;
                j.suspend_reasons = SuspendReason::NetworkLost.bit();
                j.lease = None;
                if self.in_flight_upload() {
                    j.reconciliation = Reconciliation::Required;
                }
            }
            E::Suspend(r) => match self.exec {
                Exec::Runnable | Exec::Suspended if active => {
                    j.exec = Exec::Suspended;
                    j.suspend_reasons |= r.bit();
                }
                Exec::Running if active => {
                    j.phase = Phase::Queued;
                    j.exec = Exec::Suspended;
                    j.suspend_reasons = r.bit();
                    j.lease = None;
                    // A suspension is not a failure: the interrupted attempt is not counted.
                    j.attempt = j.attempt.saturating_sub(1);
                    if self.in_flight_upload() {
                        j.reconciliation = Reconciliation::Required;
                    }
                }
                _ => return self.illegal(&ev),
            },
            E::Resume(r) => {
                if !(active && self.exec == Exec::Suspended) {
                    return self.illegal(&ev);
                }
                j.suspend_reasons &= !r.bit();
                if j.suspend_reasons == 0 {
                    j.exec = Exec::Runnable;
                }
            }
            E::UserPause => match self.exec {
                Exec::Runnable if active => j.exec = Exec::Paused,
                // Pausing a running job stops its attempt (M3.3, decision E-6): the work restarts
                // from the beginning on resume. The interrupted attempt is not a failure and is not
                // counted. An upload that might have created the object waits for reconciliation.
                Exec::Running if active => {
                    j.phase = Phase::Queued;
                    j.exec = Exec::Paused;
                    j.lease = None;
                    j.attempt = j.attempt.saturating_sub(1);
                    if self.in_flight_upload() {
                        j.reconciliation = Reconciliation::Required;
                    }
                }
                _ => return self.illegal(&ev),
            },
            E::ProviderRejected => {
                if !(running && self.phase == Phase::Transferring && self.in_flight_upload()) {
                    return self.illegal(&ev);
                }
                j.remote_outcome = RemoteOutcome::NotStarted;
            }
            E::AdoptPublished => {
                if !(active
                    && self.operation == Operation::Download
                    && self.exec == Exec::Runnable
                    && self.phase == Phase::Queued)
                {
                    return self.illegal(&ev);
                }
                j.lifecycle = Lifecycle::Completed;
                j.failure = FailureClass::None;
                j.lease = None;
                j.error_code = None;
                j.next_attempt_at = None;
            }
            E::OutcomeUnknown => {
                if !(running && self.phase == Phase::Transferring && self.in_flight_upload()) {
                    return self.illegal(&ev);
                }
                j.phase = Phase::Queued;
                j.exec = Exec::Runnable;
                j.lease = None;
                j.reconciliation = Reconciliation::Required;
            }
            E::UserResume => {
                if !(active && self.exec == Exec::Paused) {
                    return self.illegal(&ev);
                }
                j.exec = Exec::Runnable;
            }
            E::UserCancel => {
                if !(active && self.exec != Exec::Cancelling) {
                    return self.illegal(&ev);
                }
                j.exec = Exec::Cancelling;
                j.suspend_reasons = 0;
                if self.in_flight_upload() {
                    j.reconciliation = Reconciliation::Required;
                    if self.exec == Exec::Running {
                        j.lease = None;
                    }
                } else {
                    j.lease = None;
                }
            }
            E::CancelDone => {
                if !(active && self.exec == Exec::Cancelling && !self.in_flight_upload()) {
                    return self.illegal(&ev);
                }
                j.lifecycle = Lifecycle::Cancelled;
                j.exec = Exec::Runnable;
                j.lease = None;
            }
            E::RecoverStaleLease => {
                let expired = self.lease.as_ref().is_some_and(|l| l.expires_at <= now);
                let cancelling = active && self.exec == Exec::Cancelling;
                if !((running || cancelling) && expired) {
                    return self.illegal(&ev);
                }
                // A cancelling job stays cancelling: only its dead worker is replaced (M3.4).
                if !cancelling {
                    j.phase = Phase::Queued;
                    j.exec = Exec::Runnable;
                }
                j.lease = None;
                if self.in_flight_upload() || self.reconciliation == Reconciliation::Running {
                    j.reconciliation = Reconciliation::Required;
                }
            }
            E::ReconcileStart { lease } => {
                if !(active
                    && self.reconciliation == Reconciliation::Required
                    && matches!(self.exec, Exec::Runnable | Exec::Cancelling))
                {
                    return self.illegal(&ev);
                }
                j.reconciliation = Reconciliation::Running;
                j.lease = Some(lease.clone());
                if self.exec == Exec::Runnable {
                    j.exec = Exec::Running;
                }
            }
            E::ReconcileFound | E::ReconcileAbsent | E::ReconcileDuplicate => {
                if !(active && self.reconciliation == Reconciliation::Running && self.is_upload()) {
                    return self.illegal(&ev);
                }
                j.reconciliation = Reconciliation::Done;
                let worker = self.exec == Exec::Running;
                match ev {
                    E::ReconcileFound => {
                        j.remote_outcome = RemoteOutcome::ConfirmedPresent;
                        if worker {
                            j.phase = Phase::Verifying;
                        }
                    }
                    E::ReconcileAbsent => {
                        j.remote_outcome = RemoteOutcome::ConfirmedAbsent;
                        if worker {
                            j.phase = Phase::Queued;
                            j.exec = Exec::Runnable;
                            j.lease = None;
                        }
                    }
                    _ => {
                        j.remote_outcome = RemoteOutcome::DuplicateFound;
                        if worker {
                            j.lifecycle = Lifecycle::Failed;
                            j.failure = FailureClass::Permanent;
                            j.error_code = Some("REMOTE_DUPLICATE".into());
                            j.exec = Exec::Runnable;
                            j.lease = None;
                        }
                    }
                }
                if !worker {
                    j.lease = None;
                }
            }
        }
        j.updated_at = now;
        j.validate()?;
        Ok(j)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn upload() -> TransferJob {
        TransferJob::new(
            JobId::from_uuid(Uuid::from_u128(1)),
            Operation::Upload,
            AssetId::from_uuid(Uuid::from_u128(2)),
            1,
            Some(ProviderId::from_uuid(Uuid::from_u128(3))),
            None,
            None,
            None,
            "k".into(),
            10,
            3,
            0,
        )
    }
    fn lease(t: Millis) -> Lease {
        Lease {
            id: "w".into(),
            expires_at: t,
        }
    }
    fn step(j: &TransferJob, e: JobEvent, now: Millis) -> TransferJob {
        j.apply(e, now).unwrap()
    }

    #[test]
    fn happy_upload_path_requires_every_step() {
        let mut j = upload();
        j = step(&j, JobEvent::Schedule { lease: lease(100) }, 1);
        j = step(&j, JobEvent::PreflightOk, 2);
        j = step(&j, JobEvent::ProviderBegan, 3);
        assert_eq!(j.remote_outcome, RemoteOutcome::InFlight);
        j = step(&j, JobEvent::ProviderStored, 4);
        assert_eq!(j.phase, Phase::Verifying);
        assert_eq!(
            j.lifecycle,
            Lifecycle::Active,
            "stored is not completed (INV-07)"
        );
        j = step(&j, JobEvent::VerifyOk, 5);
        assert_eq!(j.lifecycle, Lifecycle::Completed);
    }

    #[test]
    fn upload_cannot_complete_without_provider_confirmation() {
        let j = upload();
        let j = step(&j, JobEvent::Schedule { lease: lease(100) }, 1);
        assert!(j.apply(JobEvent::VerifyOk, 2).is_err());
        let j = step(&j, JobEvent::PreflightOk, 2);
        assert!(
            j.apply(JobEvent::ProviderStored, 3).is_err(),
            "stored without ProviderBegan is illegal"
        );
        assert!(j.apply(JobEvent::VerifyOk, 3).is_err());
    }

    #[test]
    fn g1_in_flight_upload_cannot_be_rescheduled_before_reconciliation() {
        let mut j = upload();
        j = step(&j, JobEvent::Schedule { lease: lease(10) }, 1);
        j = step(&j, JobEvent::PreflightOk, 2);
        j = step(&j, JobEvent::ProviderBegan, 3);
        // crash: lease expires
        j = step(&j, JobEvent::RecoverStaleLease, 50);
        assert_eq!(j.reconciliation, Reconciliation::Required);
        assert_eq!(j.remote_outcome, RemoteOutcome::InFlight);
        assert!(
            j.apply(JobEvent::Schedule { lease: lease(99) }, 51)
                .is_err(),
            "G-1"
        );
        assert!(j
            .apply(JobEvent::PermanentError { code: "x".into() }, 51)
            .is_err());
        // reconcile finds nothing -> same marker may be retried
        j = step(&j, JobEvent::ReconcileStart { lease: lease(90) }, 52);
        j = step(&j, JobEvent::ReconcileAbsent, 53);
        assert_eq!(j.remote_outcome, RemoteOutcome::ConfirmedAbsent);
        j = step(&j, JobEvent::Schedule { lease: lease(120) }, 54);
        assert_eq!(j.attempt, 2);
    }

    #[test]
    fn reconcile_found_resumes_at_verification_and_duplicate_fails_without_deleting() {
        let mut base = upload();
        base = step(&base, JobEvent::Schedule { lease: lease(10) }, 1);
        base = step(&base, JobEvent::PreflightOk, 2);
        base = step(&base, JobEvent::ProviderBegan, 3);
        base = step(&base, JobEvent::ConnectionLost, 4);
        assert_eq!(base.exec, Exec::Suspended);
        let r = step(&base, JobEvent::Resume(SuspendReason::NetworkLost), 5);
        assert_eq!(r.reconciliation, Reconciliation::Required);
        let started = step(&r, JobEvent::ReconcileStart { lease: lease(99) }, 6);
        let found = step(&started, JobEvent::ReconcileFound, 7);
        assert_eq!(found.phase, Phase::Verifying);
        assert_eq!(
            step(&found, JobEvent::VerifyOk, 8).lifecycle,
            Lifecycle::Completed
        );
        let dup = step(&started, JobEvent::ReconcileDuplicate, 7);
        assert_eq!(dup.lifecycle, Lifecycle::Failed);
        assert_eq!(dup.error_code.as_deref(), Some("REMOTE_DUPLICATE"));
    }

    #[test]
    fn cancel_of_in_flight_upload_reconciles_first() {
        let mut j = upload();
        j = step(&j, JobEvent::Schedule { lease: lease(10) }, 1);
        j = step(&j, JobEvent::PreflightOk, 2);
        j = step(&j, JobEvent::ProviderBegan, 3);
        j = step(&j, JobEvent::UserCancel, 4);
        assert_eq!(j.reconciliation, Reconciliation::Required);
        assert!(j.apply(JobEvent::CancelDone, 5).is_err(), "G-5");
        j = step(&j, JobEvent::ReconcileStart { lease: lease(99) }, 5);
        j = step(&j, JobEvent::ReconcileFound, 6);
        j = step(&j, JobEvent::CancelDone, 7);
        assert_eq!(j.lifecycle, Lifecycle::Cancelled);
    }

    #[test]
    fn retry_backoff_and_exhaustion() {
        let mut j = upload();
        for n in 0..3 {
            j = step(&j, JobEvent::Schedule { lease: lease(1000) }, 100 * (n + 1));
            j = step(
                &j,
                JobEvent::TransientError {
                    code: "IO".into(),
                    retry_at: 100 * (n + 1) + 50,
                },
                100 * (n + 1) + 1,
            );
            if n < 2 {
                assert_eq!(j.failure, FailureClass::Retryable);
                assert!(
                    j.apply(JobEvent::Schedule { lease: lease(1) }, 100 * (n + 1) + 10)
                        .is_err(),
                    "not due yet"
                );
            }
        }
        assert_eq!(j.lifecycle, Lifecycle::Failed);
        assert_eq!(j.failure, FailureClass::Exhausted);
    }

    #[test]
    fn pause_and_suspend_are_independent() {
        let mut j = upload();
        j = step(&j, JobEvent::UserPause, 1);
        assert!(
            j.apply(JobEvent::Suspend(SuspendReason::NetworkLost), 2)
                .is_err(),
            "system events do not override a user pause (G-7)"
        );
        j = step(&j, JobEvent::UserResume, 2);
        j = step(&j, JobEvent::Suspend(SuspendReason::NetworkLost), 3);
        j = step(&j, JobEvent::Suspend(SuspendReason::AppBackgrounded), 4);
        j = step(&j, JobEvent::Resume(SuspendReason::NetworkLost), 5);
        assert_eq!(
            j.exec,
            Exec::Suspended,
            "still suspended for another reason"
        );
        j = step(&j, JobEvent::Resume(SuspendReason::AppBackgrounded), 6);
        assert_eq!(j.exec, Exec::Runnable);
    }

    #[test]
    fn m3_4_a_cancelling_job_whose_reconciler_died_is_recovered_in_place() {
        let j = step(&upload(), JobEvent::Schedule { lease: lease(100) }, 1);
        let j = step(&j, JobEvent::PreflightOk, 2);
        let j = step(&j, JobEvent::ProviderBegan, 3);
        let j = step(&j, JobEvent::UserCancel, 4);
        let j = step(&j, JobEvent::ReconcileStart { lease: lease(100) }, 5);
        assert_eq!(
            (j.exec, j.reconciliation),
            (Exec::Cancelling, Reconciliation::Running)
        );
        assert!(
            j.apply(JobEvent::RecoverStaleLease, 99).is_err(),
            "a lease that has not expired is never taken"
        );
        let r = step(&j, JobEvent::RecoverStaleLease, 100);
        assert_eq!(
            (r.exec, r.reconciliation, r.lease.is_none()),
            (Exec::Cancelling, Reconciliation::Required, true),
            "it keeps cancelling and the reconciliation starts over"
        );
        assert!(r.validate().is_ok());
        // It cannot finish while the outcome is unknown, and a new reconciliation is allowed.
        assert!(r.apply(JobEvent::CancelDone, 101).is_err());
        assert!(r
            .apply(JobEvent::ReconcileStart { lease: lease(300) }, 101)
            .is_ok());
    }
    #[test]
    fn m3_3_events_keep_the_guards() {
        // A definite provider error clears the in-flight mark so the ordinary retry events apply.
        let j = step(&upload(), JobEvent::Schedule { lease: lease(100) }, 1);
        let j = step(&j, JobEvent::PreflightOk, 2);
        let in_flight = step(&j, JobEvent::ProviderBegan, 3);
        assert!(
            in_flight
                .apply(
                    JobEvent::TransientError {
                        code: "x".into(),
                        retry_at: 9
                    },
                    4
                )
                .is_err(),
            "G-4/G-1: no retry while in flight"
        );
        let rejected = step(&in_flight, JobEvent::ProviderRejected, 4);
        assert_eq!(rejected.remote_outcome, RemoteOutcome::NotStarted);
        let retry = step(
            &rejected,
            JobEvent::TransientError {
                code: "x".into(),
                retry_at: 9,
            },
            5,
        );
        assert_eq!(
            (retry.exec, retry.phase, retry.next_attempt_at),
            (Exec::Runnable, Phase::Queued, Some(9))
        );
        assert!(
            j.apply(JobEvent::ProviderRejected, 4).is_err(),
            "only while in flight"
        );

        // An unknown outcome parks the job for reconciliation and blocks scheduling (G-1).
        let unknown = step(&in_flight, JobEvent::OutcomeUnknown, 4);
        assert_eq!(
            (
                unknown.exec,
                unknown.reconciliation,
                unknown.lease.is_none()
            ),
            (Exec::Runnable, Reconciliation::Required, true)
        );
        assert!(
            unknown
                .apply(JobEvent::Schedule { lease: lease(200) }, 10)
                .is_err(),
            "no blind retry"
        );
        assert!(unknown
            .apply(JobEvent::PermanentError { code: "x".into() }, 10)
            .is_err());
        assert!(j.apply(JobEvent::OutcomeUnknown, 4).is_err());

        // Pausing a running job stops the attempt without counting it. Resuming makes it runnable.
        let paused = step(&j, JobEvent::UserPause, 3);
        assert_eq!(
            (
                paused.exec,
                paused.phase,
                paused.attempt,
                paused.lease.is_none()
            ),
            (Exec::Paused, Phase::Queued, 0, true)
        );
        let resumed = step(&paused, JobEvent::UserResume, 4);
        let again = step(&resumed, JobEvent::Schedule { lease: lease(100) }, 5);
        assert_eq!(again.attempt, 1);
        // A paused in-flight upload cannot restart before reconciliation.
        let paused_in_flight = step(&in_flight, JobEvent::UserPause, 4);
        assert_eq!(paused_in_flight.reconciliation, Reconciliation::Required);
        let resumed = step(&paused_in_flight, JobEvent::UserResume, 5);
        assert!(resumed
            .apply(JobEvent::Schedule { lease: lease(100) }, 6)
            .is_err());
        // A system suspension of a running job is not a failed attempt either.
        let suspended = step(&j, JobEvent::Suspend(SuspendReason::AppBackgrounded), 3);
        assert_eq!(suspended.attempt, 0);
    }

    /// Model-based test: random events never produce an invalid state and never complete an upload unconfirmed.
    #[test]
    fn random_event_sequences_keep_every_guard() {
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        let events = |r: u64, now: Millis| -> JobEvent {
            match r {
                0 => JobEvent::Schedule {
                    lease: lease(now + 20),
                },
                1 => JobEvent::PreflightOk,
                2 => JobEvent::SkipToVerify,
                3 => JobEvent::PermanentError { code: "P".into() },
                4 => JobEvent::ProviderBegan,
                5 => JobEvent::ProviderStored,
                6 => JobEvent::VerifyOk,
                7 => JobEvent::VerifyMismatch { code: "M".into() },
                8 => JobEvent::TransientError {
                    code: "T".into(),
                    retry_at: now + 5,
                },
                9 => JobEvent::RateLimited { retry_at: now + 9 },
                10 => JobEvent::ConnectionLost,
                11 => JobEvent::Suspend(SuspendReason::AppBackgrounded),
                12 => JobEvent::Resume(SuspendReason::AppBackgrounded),
                13 => JobEvent::UserPause,
                14 => JobEvent::UserResume,
                15 => JobEvent::UserCancel,
                16 => JobEvent::CancelDone,
                17 => JobEvent::Exhaust,
                18 => JobEvent::RecoverStaleLease,
                19 => JobEvent::ReconcileStart {
                    lease: lease(now + 20),
                },
                20 => JobEvent::ReconcileFound,
                21 => JobEvent::ReconcileAbsent,
                22 => JobEvent::ReconcileDuplicate,
                23 => JobEvent::ProviderRejected,
                24 => JobEvent::AdoptPublished,
                _ => JobEvent::OutcomeUnknown,
            }
        };
        let (mut accepted, mut rejected) = (0u32, 0u32);
        for _ in 0..300 {
            let mut j = upload();
            let mut now = 0;
            for _ in 0..120 {
                now += 7;
                let e = events(rnd(26), now);
                match j.apply(e, now) {
                    Ok(n) => {
                        n.validate().unwrap();
                        if n.lifecycle == Lifecycle::Completed {
                            assert_eq!(n.remote_outcome, RemoteOutcome::ConfirmedPresent);
                        }
                        j = n;
                        accepted += 1;
                    }
                    Err(_) => rejected += 1,
                }
                if j.is_terminal() {
                    break;
                }
            }
        }
        assert!(
            accepted > 1000 && rejected > 1000,
            "the walk must exercise both paths ({accepted}/{rejected})"
        );
    }
}
