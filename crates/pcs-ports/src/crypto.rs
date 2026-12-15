//! Cryptographic ports (ADR-0010). The application never touches key bytes.
use pcs_domain::security::{ChainEntry, KeyGeneration};
use pcs_domain::storage::EncryptionMeta;
use pcs_domain::{AssetId, KeyId, Millis, Sha256Digest};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CryptoError {
    #[error("the key for this object is not available on this device")]
    KeyUnavailable,
    #[error("authentication failed: wrong key or damaged data")]
    AuthenticationFailed,
    #[error("malformed or unsupported envelope: {0}")]
    BadEnvelope(String),
    #[error("invalid recovery phrase: {0}")]
    BadPhrase(String),
    #[error("nonce ledger failure: {0}")]
    Nonce(String),
    #[error("random source failure")]
    Random,
    #[error("i/o failure: {0}")]
    Io(String),
}

/// Secret recovery entropy (32 bytes). The mnemonic is only an encoding of this value.
#[derive(Clone)]
pub struct RecoveryEntropy(pub [u8; 32]);
impl std::fmt::Debug for RecoveryEntropy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RecoveryEntropy([REDACTED])")
    }
}
impl Drop for RecoveryEntropy {
    fn drop(&mut self) {
        for b in self.0.iter_mut() {
            *b = 0;
        }
    }
}

#[derive(Debug)]
pub struct NewGeneration {
    pub generation: KeyGeneration,
    /// To be shown to the user once, then discarded. Never stored.
    pub entropy: RecoveryEntropy,
}

#[derive(Debug)]
pub struct Rotation {
    pub generation: KeyGeneration,
    pub chain: ChainEntry,
    pub entropy: RecoveryEntropy,
}

/// Claims wrap nonces so that no (key, nonce) pair is ever reused, across restarts (ADR-0010 section 3).
pub trait NonceLedger: Send + Sync {
    /// Returns true when the nonce was unused and is now claimed.
    fn claim(&self, key_id: KeyId, nonce: &[u8]) -> Result<bool, String>;
}

/// Metadata encrypted inside every envelope (segment 0). Lets a clean install rebuild asset identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssetMetadata {
    pub original_name: String,
    pub mime_type: String,
    pub plaintext_size: u64,
    pub plaintext_hash: Option<Sha256Digest>,
    pub created_at: Millis,
}

#[derive(Debug)]
pub struct EncryptRequest {
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub key_id: KeyId,
    pub metadata: AssetMetadata,
}

#[derive(Debug)]
pub struct EncryptOutcome {
    pub payload_hash: Sha256Digest,
    pub payload_size: u64,
    pub encryption: EncryptionMeta,
}

#[derive(Debug)]
pub struct DecryptOutcome {
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub key_id: KeyId,
    pub metadata: AssetMetadata,
    pub plaintext_hash: Sha256Digest,
    pub plaintext_size: u64,
}

/// What is visible about an envelope without any key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvelopeHeaderInfo {
    pub scheme_version: u16,
    pub envelope_version: u16,
    pub key_id: KeyId,
    pub fingerprint: [u8; 8],
    pub asset_id: AssetId,
    pub asset_version: u32,
}

pub trait KeyService: Send + Sync {
    /// Creates a new generation, stores its KEK in the device key store, returns the entropy once.
    fn create_generation(&self, now: Millis) -> Result<NewGeneration, CryptoError>;
    /// Creates generation g+1 and a chain entry wrapping the old KEK under the new one.
    fn rotate(&self, old: &KeyGeneration, now: Millis) -> Result<Rotation, CryptoError>;
    /// Validates a typed phrase against a generation (fingerprint) without storing anything.
    fn phrase_matches(&self, entropy: &RecoveryEntropy, generation: &KeyGeneration) -> bool;
    /// Derives the KEK from a phrase for each candidate generation, keeps those whose fingerprint matches,
    /// stores them in the device key store, and unlocks older generations through the chain. Returns unlocked ids.
    fn unlock(
        &self,
        entropy: &RecoveryEntropy,
        candidates: &[KeyGeneration],
        chain: &[ChainEntry],
    ) -> Result<Vec<KeyId>, CryptoError>;
    fn has_key(&self, key_id: KeyId) -> bool;
    /// Local rewrap of a catalog copy of a wrapped DEK from one generation to another (no content touched).
    fn rewrap_dek(
        &self,
        meta: &EncryptionMeta,
        asset_id: AssetId,
        asset_version: u32,
        to: KeyId,
    ) -> Result<EncryptionMeta, CryptoError>;
}

pub trait PayloadCipher: Send + Sync {
    fn encrypt(
        &self,
        req: &EncryptRequest,
        src: &mut dyn Read,
        dst: &mut dyn Write,
    ) -> Result<EncryptOutcome, CryptoError>;
    fn decrypt(
        &self,
        src: &mut dyn Read,
        dst: &mut dyn Write,
    ) -> Result<DecryptOutcome, CryptoError>;
    /// Reads only the clear header. Needs no key.
    fn read_header(&self, src: &mut dyn Read) -> Result<EnvelopeHeaderInfo, CryptoError>;
}
