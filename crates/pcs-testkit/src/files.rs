//! In-memory-friendly `LocalFiles` for tests that use `FakeProvider` (M3.0).
//!
//! It hashes with the same deterministic digest as `FakeProvider` (`fake_digest`), so a file hashed
//! here equals the `payload_hash` the fake reports for the same bytes. It reads the whole file into
//! memory, which is fine for test-sized files. Real streaming is `LocalDiskFiles` in Local Disk.
use crate::fake::fake_digest;
use pcs_ports::*;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, Default)]
pub struct FakeLocalFiles;

fn io(e: std::io::Error) -> ProviderError {
    match e.kind() {
        std::io::ErrorKind::NotFound => ProviderError::NotFound,
        std::io::ErrorKind::AlreadyExists => ProviderError::Collision(e.kind().to_string()),
        _ => ProviderError::Io(e.kind().to_string()),
    }
}

fn regular_len(path: &Path) -> PResult<u64> {
    let md = std::fs::metadata(path).map_err(io)?;
    if md.is_file() {
        Ok(md.len())
    } else {
        Err(ProviderError::NotFound)
    }
}

impl LocalFiles for FakeLocalFiles {
    fn hash_file(&self, path: PathBuf, ctx: OpContext) -> BoxFuture<'_, PResult<FileDigest>> {
        Box::pin(async move {
            ctx.check_cancel()?;
            regular_len(&path)?;
            let bytes = std::fs::read(&path).map_err(io)?;
            Ok(FileDigest {
                size: bytes.len() as u64,
                hash: fake_digest(&bytes),
            })
        })
    }

    fn file_len(&self, path: &Path) -> PResult<u64> {
        regular_len(path)
    }

    fn publish_no_replace(&self, from: &Path, to: &Path) -> PResult<()> {
        regular_len(from)?;
        std::fs::hard_link(from, to).map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => {
                ProviderError::Collision("the destination is occupied".into())
            }
            _ => io(e),
        })?;
        std::fs::remove_file(from).map_err(|e| {
            let _ = std::fs::remove_file(to);
            io(e)
        })
    }

    fn remove_file(&self, path: &Path) -> PResult<()> {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io(e)),
        }
    }
}
