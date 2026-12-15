//! Non-secret key metadata types (ADR-0010). No key material appears here.
use crate::enums::{KeyGenState, RecoveryState};
use crate::{KeyId, Millis};
use serde::{Deserialize, Serialize};

pub const SCHEME_VERSION: u16 = 1;
pub const ENVELOPE_VERSION: u16 = 1;

/// One key generation: identified by `key_id`, checked by an 8-byte fingerprint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyGeneration {
    pub key_id: KeyId,
    pub scheme_version: u16,
    pub fingerprint: [u8; 8],
    pub state: KeyGenState,
    pub created_at: Millis,
}

/// `RKEK_old` wrapped under `RKEK_new` (rotation without re-encrypting content).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainEntry {
    pub old_key_id: KeyId,
    pub new_key_id: KeyId,
    pub nonce: Vec<u8>,
    pub wrapped_old_kek: Vec<u8>,
    pub created_at: Millis,
}

/// Recovery readiness. Encrypted uploads are allowed only in `Confirmed` (INV-26).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryStatus {
    pub state: RecoveryState,
    pub active_key_id: Option<KeyId>,
    pub confirmed_at: Option<Millis>,
}

impl RecoveryStatus {
    pub fn not_configured() -> Self {
        Self {
            state: RecoveryState::NotConfigured,
            active_key_id: None,
            confirmed_at: None,
        }
    }
    pub fn allows_encrypted_uploads(&self) -> bool {
        self.state == RecoveryState::Confirmed
    }
    /// `NotConfigured | NeedsAttention -> KeyGenerated`
    pub fn key_generated(&mut self, key: KeyId) {
        self.state = RecoveryState::KeyGenerated;
        self.active_key_id = Some(key);
        self.confirmed_at = None;
    }
    /// `KeyGenerated -> Confirmed`. Any other starting state is rejected.
    pub fn confirm(&mut self, now: Millis) -> Result<(), crate::DomainError> {
        if self.state != RecoveryState::KeyGenerated {
            return Err(crate::DomainError::IllegalTransition(format!(
                "confirm from {:?}",
                self.state
            )));
        }
        self.state = RecoveryState::Confirmed;
        self.confirmed_at = Some(now);
        Ok(())
    }
    pub fn needs_attention(&mut self) {
        if self.state == RecoveryState::Confirmed {
            self.state = RecoveryState::NeedsAttention;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    #[test]
    fn recovery_state_machine() {
        let mut s = RecoveryStatus::not_configured();
        assert!(!s.allows_encrypted_uploads());
        assert!(s.confirm(1).is_err(), "cannot confirm before a key exists");
        s.key_generated(KeyId::from_uuid(Uuid::from_u128(1)));
        assert!(
            !s.allows_encrypted_uploads(),
            "KEY_GENERATED does not allow encrypted uploads"
        );
        s.confirm(2).unwrap();
        assert!(s.allows_encrypted_uploads());
        s.needs_attention();
        assert!(!s.allows_encrypted_uploads());
    }
}
