//! In-process keyed locks (M3.2, decision E-11).
//!
//! The provider does not serialize two operations on one object or trash item (see the M2.6a
//! limits). The application does, here: one operation per key at a time. The lock is **try-only**:
//! it never blocks and never waits inside a future, so it needs no runtime, cannot deadlock and
//! cannot stall an executor thread. A caller that finds the key busy reports `Busy` (or, in the
//! engine, reschedules). The guard is `Send`, so it may be held across an `await`.
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

/// Keys are 16-byte ids (a storage object id, or a job's target).
#[derive(Clone, Debug, Default)]
pub struct ItemLocks {
    held: Arc<Mutex<HashSet<[u8; 16]>>>,
}

/// Releases its key when dropped.
#[derive(Debug)]
pub struct ItemGuard {
    held: Arc<Mutex<HashSet<[u8; 16]>>>,
    key: [u8; 16],
}

impl ItemLocks {
    pub fn new() -> Self {
        Self::default()
    }

    /// `Some(guard)` if nobody holds `key`, `None` if another operation does.
    pub fn try_lock(&self, key: [u8; 16]) -> Option<ItemGuard> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        held.insert(key).then(|| ItemGuard {
            held: self.held.clone(),
            key,
        })
    }

    pub fn is_locked(&self, key: [u8; 16]) -> bool {
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
    }
}

impl Drop for ItemGuard {
    fn drop(&mut self) {
        self.held
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_per_key_and_release_on_drop() {
        let l = ItemLocks::new();
        let a = l.try_lock([1; 16]).unwrap();
        assert!(l.try_lock([1; 16]).is_none(), "busy");
        assert!(l.try_lock([2; 16]).is_some(), "other keys are independent");
        assert!(l.is_locked([1; 16]));
        drop(a);
        assert!(!l.is_locked([1; 16]));
        assert!(l.try_lock([1; 16]).is_some());
    }

    #[test]
    fn many_threads_never_hold_one_key_together() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let l = ItemLocks::new();
        let (inside, wins) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..2_000 {
                        if let Some(_g) = l.try_lock([9; 16]) {
                            assert_eq!(inside.fetch_add(1, Ordering::SeqCst), 0, "two holders");
                            wins.fetch_add(1, Ordering::SeqCst);
                            inside.fetch_sub(1, Ordering::SeqCst);
                        }
                    }
                });
            }
        });
        assert!(wins.load(Ordering::SeqCst) > 0);
        assert!(!l.is_locked([9; 16]));
    }

    #[test]
    fn the_guard_is_send() {
        fn needs_send<T: Send>(_: &T) {}
        let l = ItemLocks::new();
        let g = l.try_lock([3; 16]).unwrap();
        needs_send(&g);
    }
}
