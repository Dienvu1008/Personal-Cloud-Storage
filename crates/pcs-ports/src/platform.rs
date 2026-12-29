//! What the operating platform currently allows (M3.0; ADR-0011 "Platform execution model").
//!
//! The scheduler asks this port before starting or continuing work. It never assumes a background
//! mechanism. Android and iOS adapters come later (M5 and the device milestones). M3 has a port,
//! the always-allowed default for desktop, and a scripted fake in the test kit.

/// A snapshot of platform restrictions at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExecutionPolicy {
    /// Bit set of `pcs_domain::transfer::SuspendReason` values that currently hold (for example
    /// `NetworkLost` or `AppBackgrounded`). Zero means nothing restricts execution.
    pub suspend_reasons: u32,
}

pub trait PlatformExecution: Send + Sync {
    /// Current restrictions. Cheap and non-blocking: the scheduler calls it often.
    fn policy(&self) -> ExecutionPolicy;
}

/// Desktop default: nothing restricts execution.
#[derive(Clone, Copy, Debug, Default)]
pub struct AlwaysAllowed;

impl PlatformExecution for AlwaysAllowed {
    fn policy(&self) -> ExecutionPolicy {
        ExecutionPolicy::default()
    }
}
