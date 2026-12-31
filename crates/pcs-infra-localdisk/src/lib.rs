//! Local Disk storage provider (docs/02-architecture/local-disk-provider.md).
//!
//! Implements the async `StorageProvider` contract with a bounded worker pool (no async runtime).
//! Writes only inside a managed root, `.pcs-tmp/` staging and the provider-managed `.pcs-trash/` (O-3).
#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod files;
pub mod locator;
pub mod meta;
pub mod pool;
pub mod provider;
mod sandbox;
mod scan;
pub mod stream;
mod trash;
mod uid;

pub use files::LocalDiskFiles;
pub use provider::{
    IoHooks, LocalDiskConfig, LocalDiskProvider, NoHooks, RecoveryReport, RootKind,
};
pub use stream::{ChunkHook, CHUNK};
