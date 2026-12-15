//! String-backed enums used by the catalog, database and manifest.
use crate::DomainError;
use serde::{Deserialize, Serialize};

macro_rules! str_enum {
    ($(#[$m:meta])* $name:ident { $($var:ident = $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
        pub enum $name { $(#[serde(rename = $s)] $var),+ }
        impl $name {
            pub fn as_str(&self) -> &'static str { match self { $(Self::$var => $s),+ } }
            pub fn parse(s: &str) -> Result<Self, DomainError> {
                match s { $($s => Ok(Self::$var),)+ other => Err(DomainError::UnknownEnum { kind: stringify!($name), value: other.to_string() }) }
            }
        }
    };
}

str_enum!(ProviderType { LocalDisk = "LOCAL_DISK", Telegram = "TELEGRAM" });
str_enum!(AccountStatus { Active = "ACTIVE", AuthRequired = "AUTH_REQUIRED", Disabled = "DISABLED", Removed = "REMOVED" });
str_enum!(ConnectionStatus { Connected = "CONNECTED", Offline = "OFFLINE", Error = "ERROR", Disabled = "DISABLED" });
str_enum!(EncryptionPolicy { Off = "OFF", OnForNewUploads = "ON_FOR_NEW_UPLOADS", PerUploadPrompt = "PER_UPLOAD_PROMPT" });
str_enum!(AssetStatus { Importing = "IMPORTING", Active = "ACTIVE", Trashed = "TRASHED", Purged = "PURGED" });
str_enum!(EntryStatus { Active = "ACTIVE", Trashed = "TRASHED", Purged = "PURGED" });
str_enum!(EntryKind { Primary = "PRIMARY", Reference = "REFERENCE" });
str_enum!(Layout { Whole = "WHOLE" });
str_enum!(EncryptionMode { None = "NONE", PcsEnvelopeV1 = "PCS_ENVELOPE_V1" });
str_enum!(ObjectState { Pending = "PENDING", Present = "PRESENT", Missing = "MISSING", Unknown = "UNKNOWN", Trashed = "TRASHED", Deleting = "DELETING", Deleted = "DELETED" });
str_enum!(Verification { Unverified = "UNVERIFIED", VerifiedSize = "VERIFIED_SIZE", VerifiedHash = "VERIFIED_HASH", Failed = "FAILED" });
str_enum!(Operation { Upload = "UPLOAD", Download = "DOWNLOAD", Verify = "VERIFY", DeleteRemote = "DELETE_REMOTE" });
str_enum!(Lifecycle { Active = "ACTIVE", Completed = "COMPLETED", Failed = "FAILED", Cancelled = "CANCELLED" });
str_enum!(Phase { Queued = "QUEUED", Preparing = "PREPARING", Transferring = "TRANSFERRING", Verifying = "VERIFYING" });
str_enum!(Exec { Runnable = "RUNNABLE", Running = "RUNNING", Paused = "PAUSED", Suspended = "SUSPENDED", Cancelling = "CANCELLING" });
str_enum!(FailureClass { None = "NONE", Retryable = "RETRYABLE", RateLimited = "RATE_LIMITED", Permanent = "PERMANENT", Exhausted = "EXHAUSTED" });
str_enum!(RemoteOutcome { NotStarted = "NOT_STARTED", InFlight = "IN_FLIGHT", ConfirmedPresent = "CONFIRMED_PRESENT", ConfirmedAbsent = "CONFIRMED_ABSENT", DuplicateFound = "DUPLICATE_FOUND" });
str_enum!(Reconciliation { None = "NONE", Required = "REQUIRED", Running = "RUNNING", Done = "DONE" });
str_enum!(ConflictKind {
    RemoteMissing = "REMOTE_MISSING", RemoteSizeMismatch = "REMOTE_SIZE_MISMATCH", RemoteHashMismatch = "REMOTE_HASH_MISMATCH",
    RemoteDuplicate = "REMOTE_DUPLICATE", LocalMissing = "LOCAL_MISSING", UploadOutcomeUnknown = "UPLOAD_OUTCOME_UNKNOWN",
    KeyUnavailable = "KEY_UNAVAILABLE", OrphanRemote = "ORPHAN_REMOTE",
    NameCollision = "NAME_COLLISION", LocalModified = "LOCAL_MODIFIED", TrashDamaged = "TRASH_DAMAGED",
});
str_enum!(ConflictState { Open = "OPEN", Resolved = "RESOLVED", Dismissed = "DISMISSED" });
str_enum!(RecoveryState { NotConfigured = "NOT_CONFIGURED", KeyGenerated = "KEY_GENERATED", Confirmed = "CONFIRMED", NeedsAttention = "NEEDS_ATTENTION" });
str_enum!(KeyGenState { Active = "ACTIVE", Retired = "RETIRED" });
str_enum!(
    /// Case policy for logical-name uniqueness (O-1). Separate from NFC and from physical file systems.
    CasePolicy { Insensitive = "INSENSITIVE", Sensitive = "SENSITIVE" }
);

impl Default for CasePolicy {
    /// Approved default (O-1).
    fn default() -> Self {
        CasePolicy::Insensitive
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_unknown() {
        assert_eq!(
            Exec::parse(Exec::Suspended.as_str()).unwrap(),
            Exec::Suspended
        );
        assert!(Exec::parse("nope").is_err());
        assert_eq!(
            serde_json::to_string(&Verification::VerifiedHash).unwrap(),
            "\"VERIFIED_HASH\""
        );
    }
}
