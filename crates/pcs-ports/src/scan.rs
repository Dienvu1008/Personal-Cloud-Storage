//! Directory scanning for imports from a user-selected folder (D-1).
//!
//! This is NOT part of the generic `StorageProvider` contract. Only a provider that exposes a
//! browsable directory implements it (Local Disk user-directory roots). Telegram and other
//! providers never need it.
//!
//! Rules every implementation follows:
//! - Paths are relative to the selected root. Absolute paths are never returned or reported.
//! - Path components are returned exactly as stored on disk (valid Unicode, never normalized).
//!   Logical PCS names are derived from them by the application (NFC), physical names never change.
//! - Links, junctions and other reparse points are never followed. They are reported as skipped.
//! - Names that are not valid Unicode are reported as skipped, never replaced or renamed.
//! - Enumeration is paged with an opaque cursor. Memory use is bounded by the page size and the
//!   largest single directory, never by the size of the whole tree.
use crate::provider::{BoxFuture, OpContext, PResult};
use pcs_domain::storage::{ProviderLocator, SourceFingerprint};

/// Opaque position in a scan. Only the implementation that produced it can interpret it.
#[derive(Clone, PartialEq, Eq)]
pub struct ScanCursor(pub Vec<u8>);

impl std::fmt::Debug for ScanCursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The cursor encodes a relative path; it is not printed.
        write!(f, "ScanCursor({} bytes)", self.0.len())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanRequest {
    pub cursor: Option<ScanCursor>,
    /// Upper bound on `entries.len() + skipped.len()` in the returned page.
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedFile {
    /// Opaque locator for later access through the provider (`get`, `verify`, `trash`).
    pub locator: ProviderLocator,
    /// Path below the root, one element per component, exactly as read from disk.
    pub components: Vec<String>,
    /// What the file system reported at scan time.
    pub fingerprint: SourceFingerprint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanEntry {
    /// A directory, emitted before its contents.
    Directory {
        components: Vec<String>,
    },
    File(ScannedFile),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    PermissionDenied,
    /// A name or path PCS cannot represent safely (for example `:` or control characters, or too long).
    UnsupportedPath,
    /// Symbolic link, junction or other reparse point. Not followed.
    Link,
    NonUnicodeName,
    UnreadableDirectory,
    /// A folder that is itself a PCS storage location. Never imported as user content.
    NestedRoot,
    /// Not a regular file or directory (device, socket, pipe).
    NotAFile,
    Io,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedItem {
    /// Path below the root, for display only. A component that is not valid Unicode is shown with
    /// U+FFFD replacement characters. This text is never used as a name or to access the file.
    pub display_path: String,
    pub reason: SkipReason,
    /// Short, non-sensitive detail (an error kind). Never contains an absolute path.
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanPage {
    pub entries: Vec<ScanEntry>,
    pub skipped: Vec<SkippedItem>,
    /// `None` when the scan is complete.
    pub next: Option<ScanCursor>,
}

pub trait DirectoryScan: Send + Sync {
    /// Returns the next page in a stable depth-first order (directories before their contents).
    /// Read-only: never creates, changes or opens a scanned file for writing.
    fn scan(&self, req: ScanRequest, ctx: OpContext) -> BoxFuture<'_, PResult<ScanPage>>;
}
