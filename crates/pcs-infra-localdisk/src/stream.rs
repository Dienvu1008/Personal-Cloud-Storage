//! Bounded-memory streaming with SHA-256, cancellation checks and progress (O-4, L-12).
use pcs_domain::Sha256Digest;
use pcs_ports::{OpContext, PResult, ProviderError};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

/// One chunk is the unit of I/O between cancellation checks (CN-1: at most 1 MiB).
pub const CHUNK: usize = 1024 * 1024;

/// Hook for deterministic tests: called before every chunk.
pub trait ChunkHook: Send + Sync {
    fn before_chunk(&self) {}
}

pub fn finish(h: Sha256) -> Sha256Digest {
    let out = h.finalize();
    let mut a = [0u8; 32];
    a.copy_from_slice(&out);
    Sha256Digest(a)
}

/// Copies `src` to `dst` (if any) in chunks, hashing everything read. Returns (bytes, digest).
/// Memory use is one reusable buffer of `chunk` bytes, independent of the stream length.
pub fn copy_hash(
    src: &mut dyn Read,
    mut dst: Option<&mut dyn Write>,
    chunk: usize,
    ctx: &OpContext,
    total_hint: u64,
    hook: &dyn ChunkHook,
) -> PResult<(u64, Sha256Digest)> {
    let mut buf = vec![0u8; chunk.clamp(4096, CHUNK)];
    let mut h = Sha256::new();
    let mut done: u64 = 0;
    let mut last_report: u64 = 0;
    loop {
        ctx.check_cancel()?;
        hook.before_chunk();
        let n = read_full(src, &mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        if let Some(d) = dst.as_mut() {
            d.write_all(&buf[..n]).map_err(io_err)?;
        }
        done += n as u64;
        if let Some(p) = &ctx.progress {
            if done - last_report >= CHUNK as u64 {
                p.report(done, total_hint);
                last_report = done;
            }
        }
    }
    if let Some(p) = &ctx.progress {
        p.report(done, total_hint);
    }
    Ok((done, finish(h)))
}

/// Fills `buf` as far as possible (short reads are retried) and returns the byte count.
fn read_full(src: &mut dyn Read, buf: &mut [u8]) -> PResult<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match src.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(io_err(e)),
        }
    }
    Ok(filled)
}

/// Maps an I/O error to the provider error classes (provider-contract.md section 8).
pub fn io_err(e: std::io::Error) -> ProviderError {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::NotFound => ProviderError::NotFound,
        K::AlreadyExists => ProviderError::Collision(e.to_string()),
        K::StorageFull | K::QuotaExceeded => ProviderError::InsufficientSpace {
            needed: None,
            available: None,
        },
        K::PermissionDenied | K::ReadOnlyFilesystem => ProviderError::Permanent(e.to_string()),
        _ => ProviderError::Io(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHook;
    impl ChunkHook for NoHook {}

    /// A reader that records the largest buffer it was asked to fill.
    struct Recorder {
        left: u64,
        max_request: usize,
    }
    impl Read for Recorder {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.max_request = self.max_request.max(buf.len());
            let n = (buf.len() as u64).min(self.left) as usize;
            buf[..n].fill(0x5A);
            self.left -= n as u64;
            Ok(n)
        }
    }

    #[test]
    fn l12_memory_is_bounded_by_one_chunk_regardless_of_length() {
        let mut r = Recorder {
            left: 40 * 1024 * 1024 + 17,
            max_request: 0,
        };
        let ctx = OpContext::new("t", "t");
        let (n, _) = copy_hash(&mut r, None, CHUNK, &ctx, 0, &NoHook).unwrap();
        assert_eq!(n, 40 * 1024 * 1024 + 17);
        assert!(
            r.max_request <= CHUNK,
            "requested {} bytes at once",
            r.max_request
        );
    }

    #[test]
    fn sha256_known_answer() {
        // FIPS 180-2 test vector for "abc".
        let ctx = OpContext::new("t", "t");
        let (_, d) = copy_hash(&mut &b"abc"[..], None, CHUNK, &ctx, 3, &NoHook).unwrap();
        assert_eq!(
            d.to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn cancellation_is_checked_between_chunks() {
        let mut r = Recorder {
            left: 10 * 1024 * 1024,
            max_request: 0,
        };
        let ctx = OpContext::new("t", "t");
        ctx.cancel.cancel();
        assert_eq!(
            copy_hash(&mut r, None, CHUNK, &ctx, 0, &NoHook),
            Err(ProviderError::Cancelled)
        );
    }
}
