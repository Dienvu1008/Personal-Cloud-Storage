//! Storage provider contract v1 (docs/02-architecture/provider-contract.md, C-1 as modified).
//!
//! Provider operations are asynchronous and runtime-independent: they return standard-library
//! futures (`BoxFuture`). No executor, timer or reactor is required or assumed. Domain rules and
//! short repository operations stay synchronous elsewhere.
use crate::runtime::{CancelToken, Failpoints, NoFailpoints, ProgressSink};
use pcs_domain::delete::Confirmation;
use pcs_domain::enums::ProviderType;
use pcs_domain::storage::ProviderLocator;
use pcs_domain::{AssetId, Millis, Sha256Digest, StorageObjectId};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use thiserror::Error;

/// A boxed, `Send` future. Object-safe, so `Arc<dyn StorageProvider>` works with any executor.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type PResult<T> = Result<T, ProviderError>;

/// Static facts about a provider instance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderDescriptor {
    pub provider_type: ProviderType,
    /// Version of the locator encoding this provider writes.
    pub locator_version: u32,
    /// Short human-readable kind, for diagnostics.
    pub kind: &'static str,
}

/// Capabilities are explicit. Nothing is assumed (INV-16).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCapabilities {
    /// `put` is available for this instance (for example false for a Local Disk user directory, O-3).
    pub put: bool,
    /// Largest object accepted right now. `None` = unknown.
    pub max_object_size: Option<u64>,
    pub range_get: bool,
    pub resumable_put: bool,
    pub resumable_get: bool,
    /// Physical deletion goes through a provider trash (`trash`, `restore`, `purge`).
    pub trash: bool,
    pub list_objects: bool,
    pub find_by_marker: bool,
    /// Algorithm name when the provider returns a trusted content hash.
    pub provider_content_hash: Option<&'static str>,
    /// Free space, when the provider can measure it.
    pub free_space: Option<u64>,
}

/// Per-operation context. Cloned into each call (owned arguments, design rule 1).
#[derive(Clone)]
pub struct OpContext {
    /// Correlation id for diagnostics.
    pub op_id: String,
    pub idempotency_key: String,
    /// Cooperative cancellation (CN-1).
    pub cancel: CancelToken,
    pub progress: Option<Arc<dyn ProgressSink>>,
    /// Failure injection. `NoFailpoints` in production.
    pub failpoints: Arc<dyn Failpoints>,
}

impl std::fmt::Debug for OpContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpContext")
            .field("op_id", &self.op_id)
            .field("idempotency_key", &self.idempotency_key)
            .finish_non_exhaustive()
    }
}

impl OpContext {
    pub fn new(op_id: &str, idempotency_key: &str) -> Self {
        Self {
            op_id: op_id.into(),
            idempotency_key: idempotency_key.into(),
            cancel: CancelToken::new(),
            progress: None,
            failpoints: Arc::new(NoFailpoints),
        }
    }
    pub fn with_cancel(mut self, cancel: CancelToken) -> Self {
        self.cancel = cancel;
        self
    }
    pub fn with_progress(mut self, sink: Arc<dyn ProgressSink>) -> Self {
        self.progress = Some(sink);
        self
    }
    pub fn with_failpoints(mut self, fp: Arc<dyn Failpoints>) -> Self {
        self.failpoints = fp;
        self
    }
    /// `Err(Cancelled)` when cancellation was requested.
    pub fn check_cancel(&self) -> PResult<()> {
        if self.cancel.is_cancelled() {
            Err(ProviderError::Cancelled)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ProviderError {
    #[error("temporary failure: {0}")]
    Retryable(String),
    #[error("rate limited, wait {wait_ms} ms")]
    RateLimited { wait_ms: u64 },
    #[error("permanent failure: {0}")]
    Permanent(String),
    #[error("authentication required")]
    AuthRequired,
    #[error("unsupported: {0}")]
    Unsupported(&'static str),
    #[error("object not found")]
    NotFound,
    #[error("object of {size} bytes exceeds the provider limit of {limit} bytes")]
    TooLarge { size: u64, limit: u64 },
    #[error("insufficient space")]
    InsufficientSpace {
        needed: Option<u64>,
        available: Option<u64>,
    },
    /// A name, object or trash slot is already taken. Never resolved by overwriting.
    #[error("collision: {0}")]
    Collision(String),
    #[error("invalid locator: {0}")]
    InvalidLocator(String),
    #[error("cancelled")]
    Cancelled,
    /// The provider is shutting down or its workers are gone.
    #[error("provider unavailable: {0}")]
    Unavailable(String),
    #[error("i/o failure: {0}")]
    Io(String),
    /// A failpoint simulated process death. Tests only: the caller must stop immediately.
    #[error("simulated crash at {0}")]
    SimulatedCrash(&'static str),
}

/// Provider-defined bytes that let a later call continue an interrupted transfer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeToken(pub Vec<u8>);

/// Clear (unencrypted) hints written next to an object. `None` when the payload is encrypted (ADR-0013).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectHints {
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub name: String,
}

#[derive(Debug)]
pub struct PutRequest {
    pub object_id: StorageObjectId,
    /// Bytes to store (already encrypted when encryption applies).
    pub source_path: PathBuf,
    pub expected_size: u64,
    /// Opaque token stored with the object, so it can be found after an unknown outcome (ADR-0011).
    pub marker: String,
    pub hints: Option<ObjectHints>,
    /// Must be `None` unless `capabilities.resumable_put`.
    pub resume: Option<ResumeToken>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PutOutcome {
    Stored {
        locator: ProviderLocator,
        stored_size: u64,
        payload_hash: Sha256Digest,
    },
    /// The provider cannot tell whether the object became visible. Reconcile before any retry (G-1).
    Unknown,
}

#[derive(Debug)]
pub struct GetRequest {
    pub locator: ProviderLocator,
    /// Temporary file the provider writes completely. It must not exist yet. The caller verifies and
    /// renames it into place (INV-09). The provider never creates the final destination.
    pub temp_path: PathBuf,
    /// Must be `None` unless `capabilities.resumable_get`.
    pub resume: Option<ResumeToken>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GetOutcome {
    pub size: u64,
    pub payload_hash: Sha256Digest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VerifyLevel {
    /// Size only. Cheap. Does not prove content.
    Size,
    /// Re-read the stored bytes and hash them.
    Hash,
}

#[derive(Debug, PartialEq, Eq)]
pub struct VerificationReport {
    pub exists: bool,
    pub size: Option<u64>,
    pub payload_hash: Option<Sha256Digest>,
    pub level: VerifyLevel,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderObjectMetadata {
    pub locator: ProviderLocator,
    pub size: u64,
    pub marker: Option<String>,
    pub hints: Option<ObjectHints>,
    /// True when the stored bytes start with the PCS envelope magic.
    pub is_envelope: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCursor(pub String);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListRequest {
    pub cursor: Option<ProviderCursor>,
    pub limit: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProviderPage {
    pub items: Vec<ProviderObjectMetadata>,
    pub next: Option<ProviderCursor>,
}

/// Opaque, provider-owned reference to an item in the provider's trash.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TrashRef(pub Vec<u8>);

#[derive(Debug, PartialEq, Eq)]
pub struct TrashOutcome {
    pub trash: TrashRef,
}

#[derive(Clone, Debug)]
pub struct RestoreRequest {
    pub trash: TrashRef,
    /// Restore somewhere else when the original location is taken. Never overwrites.
    pub alternative: Option<ProviderLocator>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct RestoreOutcome {
    pub locator: ProviderLocator,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrashItemState {
    /// Complete and restorable.
    Trashed,
    /// Metadata missing, unreadable or inconsistent with the payload. Never purged automatically.
    Damaged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashItem {
    pub trash: TrashRef,
    pub state: TrashItemState,
    pub original_locator: Option<ProviderLocator>,
    pub size: Option<u64>,
    pub payload_hash: Option<Sha256Digest>,
    pub trashed_at: Option<Millis>,
}

/// Explicit confirmation naming one trash item (C-5 condition 4, INV-19).
/// The application constructs it only after the last-valid-copy check (INV-11, M3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PurgeConfirmation {
    pub trash: TrashRef,
    pub confirmed: Confirmation,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PurgeOutcome {
    Purged,
    AlreadyAbsent,
}

pub trait StorageProvider: Send + Sync {
    fn descriptor(&self) -> ProviderDescriptor;
    /// Pure parse and validation. No I/O.
    fn validate_locator(&self, locator: &ProviderLocator) -> PResult<()>;
    fn capabilities(&self) -> BoxFuture<'_, PResult<ProviderCapabilities>>;
    fn list_objects(
        &self,
        req: ListRequest,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<ProviderPage>>;
    fn object_metadata(
        &self,
        locator: ProviderLocator,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<ProviderObjectMetadata>>;
    fn find_by_marker(
        &self,
        marker: String,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<Vec<ProviderObjectMetadata>>>;
    fn put(&self, req: PutRequest, ctx: OpContext) -> BoxFuture<'_, PResult<PutOutcome>>;
    fn get(&self, req: GetRequest, ctx: OpContext) -> BoxFuture<'_, PResult<GetOutcome>>;
    fn verify(
        &self,
        locator: ProviderLocator,
        level: VerifyLevel,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<VerificationReport>>;
    fn trash(
        &self,
        locator: ProviderLocator,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<TrashOutcome>>;
    fn restore(
        &self,
        req: RestoreRequest,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<RestoreOutcome>>;
    fn list_trash(&self, ctx: OpContext) -> BoxFuture<'_, PResult<Vec<TrashItem>>>;
    fn purge(
        &self,
        confirmation: PurgeConfirmation,
        ctx: OpContext,
    ) -> BoxFuture<'_, PResult<PurgeOutcome>>;
}

#[cfg(test)]
mod tests {
    use super::*;
    // AT-7: object safety and Send are compile-time properties.
    fn _object_safe(_: Arc<dyn StorageProvider>) {}
    fn _send<T: Send>() {}
    fn _future_is_send(p: &dyn StorageProvider) {
        fn assert_send<T: Send>(_: &T) {}
        let f = p.capabilities();
        assert_send(&f);
    }
    #[test]
    fn op_context_cancellation_is_cooperative() {
        let ctx = OpContext::new("op", "key");
        assert!(ctx.check_cancel().is_ok());
        ctx.cancel.cancel();
        assert_eq!(ctx.check_cancel(), Err(ProviderError::Cancelled));
        _send::<OpContext>();
    }
}
