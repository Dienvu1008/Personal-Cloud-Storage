//! Production clock and id generator (M3.0, decisions E-2 and E-3). Standard library only.
//!
//! Ids are UUIDv7 laid out by hand (RFC 9562 section 5.7, method 1): a 48-bit millisecond
//! timestamp, the version, a 12-bit counter, the variant, and 62 random bits. They are not secrets
//! and not key material: the random part only keeps two processes from producing the same id. Its
//! source is std's `RandomState`, which the standard library seeds from the operating system but
//! does not document as cryptographic. Key-grade randomness is the `RandomSource` port of M4.
use pcs_domain::Millis;
use pcs_ports::{Clock, IdGenerator};
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Wall-clock time in milliseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> Millis {
        match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
            Err(e) => -i64::try_from(e.duration().as_millis()).unwrap_or(i64::MAX),
        }
    }
}

const TS_MASK: u64 = (1 << 48) - 1;
const COUNTER_MAX: u16 = 0x0FFF;
const RAND_B_MASK: u64 = (1 << 62) - 1;

fn random_u64() -> u64 {
    static CALLS: AtomicU64 = AtomicU64::new(0);
    let mut h = RandomState::new().build_hasher();
    h.write_u64(CALLS.fetch_add(1, Ordering::Relaxed));
    h.write_u32(std::process::id());
    h.finish()
}

/// UUIDv7 generator. Ids from one generator are strictly increasing, even if the clock stands
/// still or jumps backwards: the generator then keeps its last timestamp and counts up, and moves
/// the timestamp forward when the counter is used up.
pub struct UuidV7Generator {
    clock: Arc<dyn Clock>,
    last: Mutex<(u64, u16)>,
}

impl std::fmt::Debug for UuidV7Generator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UuidV7Generator").finish_non_exhaustive()
    }
}

impl UuidV7Generator {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            last: Mutex::new((0, 0)),
        }
    }

    /// A generator on the system clock.
    pub fn system() -> Self {
        Self::new(Arc::new(SystemClock))
    }
}

impl IdGenerator for UuidV7Generator {
    fn new_id(&self) -> [u8; 16] {
        let now = u64::try_from(self.clock.now_ms()).unwrap_or(0) & TS_MASK;
        let (ts, counter) = {
            let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
            let (last_ts, last_counter) = *last;
            let next = if now > last_ts {
                (now, 0)
            } else if last_counter < COUNTER_MAX {
                (last_ts, last_counter + 1)
            } else {
                ((last_ts + 1) & TS_MASK, 0)
            };
            *last = next;
            next
        };
        let rand_b = random_u64() & RAND_B_MASK;
        let mut id = [0u8; 16];
        id[..6].copy_from_slice(&ts.to_be_bytes()[2..]);
        id[6] = 0x70 | u8::try_from(counter >> 8).unwrap_or(0);
        id[7] = u8::try_from(counter & 0xFF).unwrap_or(0);
        id[8..].copy_from_slice(&(rand_b | (0b10 << 62)).to_be_bytes());
        id
    }
}
