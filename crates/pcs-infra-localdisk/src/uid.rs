//! Collision-resistant 128-bit identifiers for trash operations and root identity, without a new
//! dependency (M2.4 review item 1).
//!
//! The id is the first 16 bytes of SHA-256 over:
//! - keys from `std::collections::hash_map::RandomState`, which std seeds per thread from the
//!   operating system's random source (std documents the keys as random, but does not promise
//!   cryptographic quality),
//! - a process-wide counter, so ids within one process never repeat,
//! - the process id, the thread id and the current time in nanoseconds.
//!
//! Uniqueness inside a root is also enforced by create-new semantics wherever an id names a file
//! or directory, so a collision could only ever produce an error, never an overwrite.
use sha2::{Digest, Sha256};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

pub fn unique_id() -> [u8; 16] {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = Sha256::new();
    h.update(b"pcs-localdisk-uid-v1");
    for i in 0u64..2 {
        let mut x = RandomState::new().build_hasher();
        x.write_u64(i);
        h.update(x.finish().to_le_bytes());
    }
    h.update(COUNTER.fetch_add(1, Ordering::SeqCst).to_le_bytes());
    h.update(std::process::id().to_le_bytes());
    h.update(format!("{:?}", std::thread::current().id()).as_bytes());
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.update(nanos.to_le_bytes());
    let d = h.finalize();
    let mut out = [0u8; 16];
    out.copy_from_slice(&d[..16]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_do_not_repeat_across_threads() {
        let ids: Vec<[u8; 16]> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..8)
                .map(|_| s.spawn(|| (0..5000).map(|_| unique_id()).collect::<Vec<_>>()))
                .collect();
            hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
        });
        let set: HashSet<_> = ids.iter().collect();
        assert_eq!(set.len(), ids.len());
    }
}
