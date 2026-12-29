//! Accounts, providers and storage objects.
//! StorageObject knows its asset and provider and NOTHING about folders or entries (INV-31).
//! Provider-specific identifiers live only inside the opaque `locator` (INV-24).
use crate::enums::*;
use crate::{
    AccountId, AssetId, DomainError, KeyId, Millis, OwnerId, ProviderId, Sha256Digest,
    StorageObjectId,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub account_id: AccountId,
    pub owner_id: OwnerId,
    pub provider_type: ProviderType,
    /// Provider's stable id for the account. Never a secret.
    pub external_ref: String,
    pub display_name: String,
    pub status: AccountStatus,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub revision: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageProvider {
    pub provider_id: ProviderId,
    pub account_id: AccountId,
    pub provider_type: ProviderType,
    pub display_name: String,
    pub connection_status: ConnectionStatus,
    /// Opaque, provider-owned configuration reference (not a secret).
    pub configuration_ref: String,
    /// Default OFF. Never retroactive (ADR-0010).
    pub encryption_policy: EncryptionPolicy,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub revision: u64,
}

/// Opaque, versioned, adapter-owned location of a stored object.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderLocator(pub Vec<u8>);
impl std::fmt::Debug for ProviderLocator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ProviderLocator({} bytes)", self.0.len())
    }
}

/// File-system metadata of an imported source file, as reported by a directory scan (D-4).
/// Equal fingerprints do NOT prove equal content. They only let a fast rescan skip re-hashing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceFingerprint {
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch, when available.
    pub modified_ns: Option<i64>,
    /// Platform identity or extra metadata (Unix: device and inode; Windows: creation time).
    pub identity: Option<Vec<u8>>,
}

/// The fingerprint recorded for one imported storage object, and when a scan last observed it.
/// Catalog freshness only. Content integrity is `StorageObject::verification`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceState {
    pub storage_object_id: StorageObjectId,
    pub fingerprint: SourceFingerprint,
    pub observed_at: Millis,
}

/// Encryption metadata kept with the storage object (ADR-0010 section 4).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncryptionMeta {
    pub key_id: KeyId,
    pub scheme_version: u16,
    pub envelope_version: u16,
    pub wrap_nonce: Vec<u8>,
    pub wrapped_dek: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageObject {
    pub storage_object_id: StorageObjectId,
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub provider_id: ProviderId,
    pub locator: Option<ProviderLocator>,
    pub locator_version: u32,
    pub layout: Layout,
    /// Stored (payload) size in bytes.
    pub size_bytes: u64,
    pub plaintext_hash: Sha256Digest,
    /// Hash of the stored bytes. Equal to `plaintext_hash` when unencrypted (ADR-0007).
    pub payload_hash: Option<Sha256Digest>,
    pub encryption_mode: EncryptionMode,
    pub encryption: Option<EncryptionMeta>,
    pub intent_marker: String,
    pub state: ObjectState,
    /// Opaque, provider-owned reference to the trash item while `state == Trashed` (C-5).
    pub trash_ref: Option<Vec<u8>>,
    pub verification: Verification,
    pub verified_at: Option<Millis>,
    pub created_at: Millis,
    pub updated_at: Millis,
    pub revision: u64,
}

impl StorageObject {
    /// Write-ahead intent: created `PENDING` and `UNVERIFIED` BEFORE any provider call (INV-23).
    #[allow(clippy::too_many_arguments)]
    pub fn new_pending(
        id: StorageObjectId,
        asset: AssetId,
        version: u32,
        provider: ProviderId,
        plaintext_hash: Sha256Digest,
        expected_size: u64,
        marker: String,
        now: Millis,
    ) -> Self {
        Self {
            storage_object_id: id,
            asset_id: asset,
            asset_version: version,
            provider_id: provider,
            locator: None,
            locator_version: 1,
            layout: Layout::Whole,
            size_bytes: expected_size,
            plaintext_hash,
            payload_hash: None,
            encryption_mode: EncryptionMode::None,
            encryption: None,
            intent_marker: marker,
            state: ObjectState::Pending,
            trash_ref: None,
            verification: Verification::Unverified,
            verified_at: None,
            created_at: now,
            updated_at: now,
            revision: 1,
        }
    }

    /// Provider reported success. This does NOT verify anything (INV-07).
    pub fn mark_stored(
        &mut self,
        locator: ProviderLocator,
        stored_size: u64,
        payload_hash: Sha256Digest,
        now: Millis,
    ) -> Result<(), DomainError> {
        if self.state != ObjectState::Pending && self.state != ObjectState::Unknown {
            return Err(DomainError::IllegalTransition(format!(
                "mark_stored from {:?}",
                self.state
            )));
        }
        self.locator = Some(locator);
        self.size_bytes = stored_size;
        self.payload_hash = Some(payload_hash);
        self.state = ObjectState::Present;
        self.verification = Verification::Unverified;
        self.verified_at = None;
        self.touch(now);
        Ok(())
    }

    /// The ONLY way to reach a verified status (INV-22). Callers pass the level that was actually checked.
    pub fn record_verification(
        &mut self,
        level: Verification,
        now: Millis,
    ) -> Result<(), DomainError> {
        if self.state != ObjectState::Present {
            return Err(DomainError::IllegalTransition(format!(
                "verify while {:?}",
                self.state
            )));
        }
        match level {
            Verification::VerifiedSize | Verification::VerifiedHash | Verification::Failed => {}
            Verification::Unverified => {
                return Err(DomainError::IllegalTransition(
                    "cannot record Unverified".into(),
                ))
            }
        }
        // Never downgrade a hash verification to a size verification.
        if self.verification == Verification::VerifiedHash && level == Verification::VerifiedSize {
            return Ok(());
        }
        self.verification = level;
        self.verified_at = Some(now);
        self.touch(now);
        Ok(())
    }

    pub fn mark_missing(&mut self, now: Millis) {
        self.state = ObjectState::Missing;
        self.touch(now);
    }
    pub fn mark_unknown(&mut self, now: Millis) {
        self.state = ObjectState::Unknown;
        self.touch(now);
    }
    /// The provider moved the physical object into its trash (C-5). Only from `Present`.
    pub fn mark_trashed(&mut self, trash_ref: Vec<u8>, now: Millis) -> Result<(), DomainError> {
        if self.state != ObjectState::Present {
            return Err(DomainError::IllegalTransition(format!(
                "trash from {:?}",
                self.state
            )));
        }
        self.state = ObjectState::Trashed;
        self.trash_ref = Some(trash_ref);
        self.touch(now);
        Ok(())
    }
    /// The provider restored the object. The locator may differ if it was restored elsewhere.
    pub fn mark_restored(
        &mut self,
        locator: ProviderLocator,
        now: Millis,
    ) -> Result<(), DomainError> {
        if self.state != ObjectState::Trashed {
            return Err(DomainError::IllegalTransition(format!(
                "restore from {:?}",
                self.state
            )));
        }
        self.state = ObjectState::Present;
        self.locator = Some(locator);
        self.trash_ref = None;
        self.touch(now);
        Ok(())
    }
    /// The provider permanently removed the trashed object. Only from `Trashed`.
    pub fn mark_purged(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.state != ObjectState::Trashed {
            return Err(DomainError::IllegalTransition(format!(
                "purge from {:?}",
                self.state
            )));
        }
        self.state = ObjectState::Deleted;
        self.touch(now);
        Ok(())
    }
    pub fn mark_deleting(&mut self, now: Millis) {
        self.state = ObjectState::Deleting;
        self.touch(now);
    }

    // Write-ahead physical removal (M3.2, INV-23). `Deleting` records the intent BEFORE the provider
    // call. Whether it is a trash or a purge shows in `trash_ref`: `None` means a copy that was
    // present is being moved to the provider's trash, `Some` means a trashed copy is being purged.

    /// Records the intent to trash (from `Present`) or to purge (from `Trashed`).
    pub fn begin_physical_removal(&mut self, now: Millis) -> Result<(), DomainError> {
        match self.state {
            ObjectState::Present | ObjectState::Trashed => {
                self.state = ObjectState::Deleting;
                self.touch(now);
                Ok(())
            }
            other => Err(DomainError::IllegalTransition(format!(
                "begin removal from {other:?}"
            ))),
        }
    }
    /// The provider trashed the copy. Only from a `Deleting` trash intent (`trash_ref` is `None`).
    pub fn complete_trash(&mut self, trash_ref: Vec<u8>, now: Millis) -> Result<(), DomainError> {
        if self.state != ObjectState::Deleting || self.trash_ref.is_some() {
            return Err(DomainError::IllegalTransition(
                "complete_trash needs a Deleting trash intent".into(),
            ));
        }
        self.state = ObjectState::Trashed;
        self.trash_ref = Some(trash_ref);
        self.touch(now);
        Ok(())
    }
    /// The provider did not remove anything: back to where the intent started.
    pub fn abort_physical_removal(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.state != ObjectState::Deleting {
            return Err(DomainError::IllegalTransition(
                "abort needs a Deleting object".into(),
            ));
        }
        self.state = if self.trash_ref.is_some() {
            ObjectState::Trashed
        } else {
            ObjectState::Present
        };
        self.touch(now);
        Ok(())
    }
    /// The provider purged the trashed copy. Only from a `Deleting` purge intent.
    pub fn complete_purge(&mut self, now: Millis) -> Result<(), DomainError> {
        if self.state != ObjectState::Deleting || self.trash_ref.is_none() {
            return Err(DomainError::IllegalTransition(
                "complete_purge needs a Deleting purge intent".into(),
            ));
        }
        self.state = ObjectState::Deleted;
        self.trash_ref = None;
        self.touch(now);
        Ok(())
    }
    /// True for a `Deleting` object whose intent was a purge.
    pub fn is_purge_intent(&self) -> bool {
        self.state == ObjectState::Deleting && self.trash_ref.is_some()
    }
    pub fn mark_deleted(&mut self, now: Millis) {
        self.state = ObjectState::Deleted;
        self.touch(now);
    }
    pub fn touch(&mut self, now: Millis) {
        self.updated_at = now;
        self.revision += 1;
    }

    /// A copy that can still be read: present and not known to be damaged. Cache entries never count (INV-06).
    pub fn is_valid_copy(&self) -> bool {
        self.state == ObjectState::Present && self.verification != Verification::Failed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;
    fn obj() -> StorageObject {
        StorageObject::new_pending(
            StorageObjectId::from_uuid(Uuid::from_u128(1)),
            AssetId::from_uuid(Uuid::from_u128(2)),
            1,
            ProviderId::from_uuid(Uuid::from_u128(3)),
            Sha256Digest([1; 32]),
            10,
            "m".into(),
            0,
        )
    }
    #[test]
    fn upload_success_alone_never_verifies() {
        let mut o = obj();
        assert_eq!(o.verification, Verification::Unverified);
        o.mark_stored(ProviderLocator(vec![1]), 10, Sha256Digest([1; 32]), 1)
            .unwrap();
        assert_eq!(o.state, ObjectState::Present);
        assert_eq!(o.verification, Verification::Unverified, "INV-07");
        o.record_verification(Verification::VerifiedHash, 2)
            .unwrap();
        assert!(o.is_valid_copy());
    }
    #[test]
    fn cannot_verify_a_pending_object_and_never_downgrades() {
        let mut o = obj();
        assert!(o
            .record_verification(Verification::VerifiedHash, 1)
            .is_err());
        o.mark_stored(ProviderLocator(vec![1]), 10, Sha256Digest([1; 32]), 1)
            .unwrap();
        o.record_verification(Verification::VerifiedHash, 2)
            .unwrap();
        o.record_verification(Verification::VerifiedSize, 3)
            .unwrap();
        assert_eq!(o.verification, Verification::VerifiedHash);
        o.record_verification(Verification::Failed, 4).unwrap();
        assert!(!o.is_valid_copy());
    }
    #[test]
    fn trash_restore_and_purge_transitions_are_explicit() {
        let mut o = obj();
        assert!(
            o.mark_trashed(vec![1], 1).is_err(),
            "a pending object cannot be trashed"
        );
        o.mark_stored(ProviderLocator(vec![1]), 10, Sha256Digest([1; 32]), 1)
            .unwrap();
        assert!(o.mark_purged(2).is_err(), "purge only from trash");
        o.mark_trashed(vec![9], 2).unwrap();
        assert_eq!(o.state, ObjectState::Trashed);
        assert!(
            !o.is_valid_copy(),
            "a trashed copy does not count as a valid copy"
        );
        o.mark_restored(ProviderLocator(vec![2]), 3).unwrap();
        assert_eq!(
            (o.state, o.trash_ref.clone(), o.locator.clone()),
            (ObjectState::Present, None, Some(ProviderLocator(vec![2])))
        );
        o.mark_trashed(vec![9], 4).unwrap();
        o.mark_purged(5).unwrap();
        assert_eq!(o.state, ObjectState::Deleted);
        assert!(o.mark_restored(ProviderLocator(vec![2]), 6).is_err());
    }

    fn present() -> StorageObject {
        let mut o = obj();
        o.mark_stored(ProviderLocator(vec![1]), 10, Sha256Digest([1; 32]), 1)
            .unwrap();
        o
    }

    #[test]
    fn write_ahead_trash_has_an_intent_and_both_exits() {
        // Intent, then the provider trashed it.
        let mut o = present();
        o.begin_physical_removal(2).unwrap();
        assert_eq!(
            (o.state, o.is_purge_intent()),
            (ObjectState::Deleting, false)
        );
        assert!(
            !o.is_valid_copy(),
            "a copy being removed is not a valid copy"
        );
        o.complete_trash(vec![7], 3).unwrap();
        assert_eq!(
            (o.state, o.trash_ref.clone()),
            (ObjectState::Trashed, Some(vec![7]))
        );
        // Intent, then the provider did nothing: back to present.
        let mut o = present();
        o.begin_physical_removal(2).unwrap();
        o.abort_physical_removal(3).unwrap();
        assert_eq!((o.state, o.trash_ref.clone()), (ObjectState::Present, None));
        assert!(o.is_valid_copy());
        // Guards.
        assert!(o.complete_trash(vec![1], 4).is_err(), "no intent");
        assert!(o.abort_physical_removal(4).is_err());
        assert!(
            obj().begin_physical_removal(1).is_err(),
            "pending cannot be removed"
        );
    }

    #[test]
    fn write_ahead_purge_keeps_the_reference_until_it_completes() {
        let mut o = present();
        o.mark_trashed(vec![9], 2).unwrap();
        o.begin_physical_removal(3).unwrap();
        assert!(o.is_purge_intent());
        assert_eq!(
            o.trash_ref,
            Some(vec![9]),
            "the item is still named while it is being purged"
        );
        assert!(
            o.complete_trash(vec![1], 4).is_err(),
            "a purge intent is not a trash intent"
        );
        // Aborting returns to the trash, still referencing the same item.
        let mut aborted = o.clone();
        aborted.abort_physical_removal(4).unwrap();
        assert_eq!(
            (aborted.state, aborted.trash_ref),
            (ObjectState::Trashed, Some(vec![9]))
        );
        o.complete_purge(5).unwrap();
        assert_eq!((o.state, o.trash_ref), (ObjectState::Deleted, None));
        assert!(present().complete_purge(1).is_err());
    }
}
