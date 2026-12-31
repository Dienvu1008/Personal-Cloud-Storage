//! The source of random bytes. Production uses the operating system. Tests inject fixed or failing
//! sources, so that every use of randomness is observable and a failure never goes unnoticed.
use pcs_ports::CryptoError;

pub trait RandomSource: Send + Sync + std::fmt::Debug {
    /// Fills `buf` with random bytes, or fails. A failure is never papered over with weaker bytes.
    fn fill(&self, buf: &mut [u8]) -> Result<(), CryptoError>;
}

/// The operating system's CSPRNG.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsRandom;

impl RandomSource for OsRandom {
    fn fill(&self, buf: &mut [u8]) -> Result<(), CryptoError> {
        getrandom::fill(buf).map_err(|_| CryptoError::Random)
    }
}
