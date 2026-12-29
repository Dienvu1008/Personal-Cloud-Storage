//! Local file operations the application needs and must not implement itself (M3.0, decision E-4).
//!
//! The application layer has no file-system code and no hashing crate. Hashing a source file before
//! an upload, publishing a downloaded file at its destination and removing temporary files go
//! through this port. Local Disk implements it with the same no-replace publication as its provider
//! (M2.6a, M3.0a).
//!
//! The digest this port returns is the digest the paired provider reports as `payload_hash` for the
//! same bytes: SHA-256 with the Local Disk implementation, a deterministic test digest with the
//! in-memory fake. Callers compare the two and never compute digests themselves.
use crate::provider::{BoxFuture, OpContext, PResult};
use pcs_domain::Sha256Digest;
use std::path::{Path, PathBuf};

/// Size and content hash of a file, from one streaming pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileDigest {
    pub size: u64,
    pub hash: Sha256Digest,
}

pub trait LocalFiles: Send + Sync {
    /// Streams the file in bounded chunks and returns its size and hash. Checks cancellation
    /// between chunks. `NotFound` when the path is missing or is not a regular file.
    fn hash_file(&self, path: PathBuf, ctx: OpContext) -> BoxFuture<'_, PResult<FileDigest>>;

    /// Size of a regular file. `NotFound` when missing or not a regular file. Short and
    /// synchronous.
    fn file_len(&self, path: &Path) -> PResult<u64>;

    /// Moves `from` to `to` without ever replacing an existing `to`, atomically with respect to
    /// other processes. `to` occupied gives `Collision` and changes nothing. The parent of `to`
    /// must exist (`NotFound` otherwise). On any error `from` is still in place and `to` is either
    /// absent or a file this call did not create. Short and synchronous.
    fn publish_no_replace(&self, from: &Path, to: &Path) -> PResult<()>;

    /// Removes a file. A missing file is success, so cleanup can be repeated.
    fn remove_file(&self, path: &Path) -> PResult<()>;
}
