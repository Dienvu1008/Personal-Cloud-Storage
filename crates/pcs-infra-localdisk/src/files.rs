//! `LocalFiles` for the local file system (M3.0, decision E-4).
//!
//! Hashing streams on a bounded worker pool of its own (one reusable buffer of at most 1 MiB per
//! file, cancellation checked between chunks), the same way provider transfers do. Publishing uses
//! the no-replace hard-link method of M2.6a: an existing destination is never replaced, even if
//! another process creates it between a check and the commit.
use crate::pool::Pool;
use crate::provider::{publish_error, IoHooks, LocalDiskConfig};
use crate::sandbox::Sandbox;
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

/// Resolves the directory of `path` once and returns it with the final name.
fn open_parent(path: &Path) -> std::io::Result<(Sandbox, PathBuf)> {
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    Ok((Sandbox::open(parent)?, PathBuf::from(name)))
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
        // Each directory is resolved once into a handle. The file names are then used inside those
        // handles only, so a directory replaced by a link after this point changes nothing (H-1).
        let (from_fs, from_name) = open_parent(from).map_err(io_err)?;
        let (to_fs, to_name) = open_parent(to).map_err(io_err)?;
        let from_id = from_fs.file_id(&from_name).map_err(io_err)?;
        if let Some(e) = self.hooks.inject("ld.files.publish") {
            return Err(publish_error(e));
        }
        from_fs
            .link_to(&from_name, Some(&from_id), &to_fs, &to_name)
            .map_err(publish_error)?;
        let removed = match self.hooks.inject("ld.files.remove_source") {
            Some(e) => Err(e),
            None => from_fs.remove_file(&from_name),
        };
        removed.map_err(|e| {
            // The link this call created is removed again, and only if the name still refers to
            // the file this call linked (H-3). An error means nothing moved.
            let _ = to_fs.remove_if_same(&to_name, &from_id);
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
