//! The storage provider contract (architecture.md section 6, refined). Synchronous in Phase 01.
use crate::runtime::{CancelToken, ProgressSink};
use pcs_domain::storage::ProviderLocator;
use pcs_domain::{AssetId, Sha256Digest, StorageObjectId};
use std::path::PathBuf;
use std::sync::Arc;
use thiserror::Error;

/// Capabilities are explicit. Nothing is assumed (INV-16). `None` means unknown or unsupported as documented per field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCapabilities {
    /// Largest object the provider accepts right now. `None` = unknown.
    pub max_object_size: Option<u64>,
    pub range_download: bool,
    pub resumable_upload: bool,
    pub remote_delete: bool,
    pub remote_metadata: bool,
    /// Algorithm name when the provider returns a trusted content hash.
    pub provider_content_hash: Option<&'static str>,
    pub streaming: bool,
    pub list_objects: bool,
    pub find_by_marker: bool,
    /// Free space available, when meaningful.
    pub free_space: Option<u64>,
}

#[derive(Clone)]
pub struct OpContext {
    pub cancel: CancelToken,
    pub progress: Option<Arc<dyn ProgressSink>>,
    pub idempotency_key: String,
}
impl std::fmt::Debug for OpContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "OpContext({})", self.idempotency_key)
    }
}
impl OpContext {
    pub fn simple(key: &str) -> Self {
        Self {
            cancel: CancelToken::new(),
            progress: None,
            idempotency_key: key.into(),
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
    #[error("cancelled")]
    Cancelled,
    #[error("i/o failure: {0}")]
    Io(String),
}

#[derive(Debug)]
pub struct UploadRequest {
    pub object_id: StorageObjectId,
    /// Bytes to store (already encrypted when encryption applies).
    pub source_path: PathBuf,
    pub expected_size: u64,
    /// Opaque token written with the object so it can be found again after an unknown outcome (ADR-0011).
    pub marker: String,
    /// Clear hints. The caller passes `None` for everything when the payload is encrypted (ADR-0013).
    pub hints: Option<ObjectHints>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectHints {
    pub asset_id: AssetId,
    pub asset_version: u32,
    pub name: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UploadOutcome {
    Stored {
        locator: ProviderLocator,
        stored_size: u64,
        payload_hash: Sha256Digest,
    },
    /// The provider cannot say whether the object was stored. Reconcile before any retry.
    Unknown,
}

#[derive(Debug)]
pub struct DownloadRequest {
    pub locator: ProviderLocator,
    /// Temporary file the provider writes completely. The caller verifies and renames it (INV-09).
    pub temp_path: PathBuf,
}

#[derive(Debug, PartialEq, Eq)]
pub struct DownloadOutcome {
    pub size: u64,
    pub payload_hash: Sha256Digest,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    AlreadyAbsent,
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
    /// Clear hints, present only for unencrypted objects.
    pub hints: Option<ObjectHints>,
    /// True when the stored bytes start with the PCS envelope magic.
    pub is_envelope: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderCursor(pub String);

#[derive(Debug, PartialEq, Eq)]
pub struct ProviderPage {
    pub items: Vec<ProviderObjectMetadata>,
    pub next: Option<ProviderCursor>,
}

pub trait StorageProvider: Send + Sync {
    fn capabilities(&self) -> Result<ProviderCapabilities, ProviderError>;
    fn validate_locator(&self, locator: &ProviderLocator) -> Result<(), ProviderError>;
    fn list_objects(
        &self,
        cursor: Option<ProviderCursor>,
        limit: usize,
        ctx: &OpContext,
    ) -> Result<ProviderPage, ProviderError>;
    fn get_object_metadata(
        &self,
        locator: &ProviderLocator,
        ctx: &OpContext,
    ) -> Result<ProviderObjectMetadata, ProviderError>;
    fn upload(&self, req: UploadRequest, ctx: &OpContext) -> Result<UploadOutcome, ProviderError>;
    fn download(
        &self,
        req: DownloadRequest,
        ctx: &OpContext,
    ) -> Result<DownloadOutcome, ProviderError>;
    fn delete(
        &self,
        locator: &ProviderLocator,
        ctx: &OpContext,
    ) -> Result<DeleteOutcome, ProviderError>;
    fn verify(
        &self,
        locator: &ProviderLocator,
        level: VerifyLevel,
        ctx: &OpContext,
    ) -> Result<VerificationReport, ProviderError>;
    fn find_by_marker(
        &self,
        marker: &str,
        ctx: &OpContext,
    ) -> Result<Vec<ProviderObjectMetadata>, ProviderError>;
}
