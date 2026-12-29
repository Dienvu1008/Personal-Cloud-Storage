//! `LocalFiles` for the local file system (M3.0, decision E-4).
//!
//! Hashing streams on a bounded worker pool of its own (one reusable buffer of at most 1 MiB per
//! file, cancellation checked between chunks), the same way provider transfers do. Publishing uses
//! the no-replace hard-link method of M2.6a: an existing destination is never replaced, even if
//! another process creates it between a check and the commit.
use crate::pool::Pool;
use crate::provider::{
    link_no_replace_with, publish_error, remove_quietly, IoHooks, LocalDiskConfig,
};
use crate::stream::{copy_hash, io_err};
use pcs_ports::*;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug)]
pub struct LocalDiskFiles {
    pool: Pool,
    chunk: usize,
    hooks: Arc<dyn IoHooks>,
}

impl LocalDiskFiles {
    /// Uses the worker count, queue capacity and chunk size of `cfg`.
    pub fn new(cfg: &LocalDiskConfig, hooks: Arc<dyn IoHooks>) -> Self {
        Self {
            pool: Pool::new(cfg.workers, cfg.queue_capacity),
            chunk: cfg.chunk,
            hooks,
        }
    }

    /// Test support: the worker pool.
    pub fn pool(&self) -> &Pool {
        &self.pool
    }
}

fn regular_file_len(path: &Path) -> PResult<u64> {
    let md = fs::metadata(path).map_err(io_err)?;
    if md.is_file() {
        Ok(md.len())
    } else {
        Err(ProviderError::NotFound)
    }
}

impl LocalFiles for LocalDiskFiles {
    fn hash_file(&self, path: PathBuf, ctx: OpContext) -> BoxFuture<'_, PResult<FileDigest>> {
        let (chunk, hooks) = (self.chunk, self.hooks.clone());
        Box::pin(self.pool.run(ctx.cancel.clone(), move || {
            ctx.check_cancel()?;
            let total = regular_file_len(&path)?;
            let mut f = fs::File::open(&path).map_err(io_err)?;
            let (size, hash) = copy_hash(&mut f, None, chunk, &ctx, total, hooks.as_ref())?;
            Ok(FileDigest { size, hash })
        }))
    }

    fn file_len(&self, path: &Path) -> PResult<u64> {
        regular_file_len(path)
    }

    fn publish_no_replace(&self, from: &Path, to: &Path) -> PResult<()> {
        regular_file_len(from)?;
        link_no_replace_with(self.hooks.as_ref(), "ld.files.publish", from, to)
            .map_err(publish_error)?;
        let removed = match self.hooks.inject("ld.files.remove_source") {
            Some(e) => Err(e),
            None => fs::remove_file(from),
        };
        removed.map_err(|e| {
            // The link this call created is removed again: an error means nothing moved.
            remove_quietly(to);
            io_err(e)
        })
    }

    fn remove_file(&self, path: &Path) -> PResult<()> {
        match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    }
}
