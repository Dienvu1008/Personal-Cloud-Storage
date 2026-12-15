//! Injected effects: time, ids, randomness, failure injection, cancellation, device key store.
use pcs_domain::{KeyId, Millis};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use thiserror::Error;

pub trait Clock: Send + Sync {
    fn now_ms(&self) -> Millis;
}

/// Generates new 16-byte identifiers (UUIDv7 in production, M3). Raw bytes keep implementers free of
/// any UUID library; domain id types are built with `from_bytes`.
pub trait IdGenerator: Send + Sync {
    fn new_id(&self) -> [u8; 16];
}

#[derive(Debug, Error)]
#[error("random source failure: {0}")]
pub struct RandomError(pub String);

pub trait RandomSource: Send + Sync {
    fn fill(&self, buf: &mut [u8]) -> Result<(), RandomError>;
}

/// A simulated process death. The engine must stop immediately, with no cleanup and no further writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("simulated crash at failpoint `{0}`")]
pub struct Crash(pub &'static str);

/// Production uses `NoFailpoints`. Tests inject crashes at named points (INV-23, fault matrix).
pub trait Failpoints: Send + Sync {
    fn hit(&self, name: &'static str) -> Result<(), Crash>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct NoFailpoints;
impl Failpoints for NoFailpoints {
    fn hit(&self, _name: &'static str) -> Result<(), Crash> {
        Ok(())
    }
}

/// Cooperative cancellation shared with provider calls.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);
impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// Requests cancellation of `token` when dropped (CN-2: dropping a provider future cancels its work).
#[derive(Debug)]
pub struct CancelOnDrop {
    token: CancelToken,
    armed: bool,
}
impl CancelOnDrop {
    pub fn new(token: CancelToken) -> Self {
        Self { token, armed: true }
    }
    /// The operation completed: dropping no longer cancels.
    pub fn disarm(&mut self) {
        self.armed = false;
    }
}
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            self.token.cancel();
        }
    }
}

/// Progress reporting. Must not block. Called at a bounded rate by providers.
pub trait ProgressSink: Send + Sync {
    fn report(&self, done_bytes: u64, total_bytes: u64);
    /// Only called by providers that declare resumable transfers.
    fn checkpoint(&self, _token: crate::provider::ResumeToken) {}
}

#[derive(Debug, Error)]
pub enum KeyStoreError {
    #[error("key store unavailable: {0}")]
    Unavailable(String),
}

/// Device-local storage for key encryption keys. The real OS keystore arrives with Phase 07 (S-06).
/// Values are raw 32-byte keys. Implementations must never log them.
pub trait DeviceKeyStore: Send + Sync {
    fn put(&self, key_id: KeyId, key: [u8; 32]) -> Result<(), KeyStoreError>;
    fn get(&self, key_id: KeyId) -> Result<Option<[u8; 32]>, KeyStoreError>;
    fn delete(&self, key_id: KeyId) -> Result<(), KeyStoreError>;
}
