//! SystemClock and UuidV7Generator (M3.0).
use pcs_core_api::{SystemClock, UuidV7Generator};
use pcs_domain::{AssetId, Millis};
use pcs_ports::{Clock, IdGenerator};
use std::collections::HashSet;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

#[derive(Debug)]
struct Manual(AtomicI64);
impl Clock for Manual {
    fn now_ms(&self) -> Millis {
        self.0.load(Ordering::SeqCst)
    }
}

fn gen_with(start: i64) -> (UuidV7Generator, Arc<Manual>) {
    let c = Arc::new(Manual(AtomicI64::new(start)));
    (UuidV7Generator::new(c.clone()), c)
}

fn ts(id: &[u8; 16]) -> u64 {
    let mut b = [0u8; 8];
    b[2..].copy_from_slice(&id[..6]);
    u64::from_be_bytes(b)
}

#[test]
fn layout_follows_rfc_9562_uuid_v7() {
    let (g, _) = gen_with(1_700_000_123_456);
    let id = g.new_id();
    assert_eq!(ts(&id), 1_700_000_123_456, "48-bit millisecond timestamp");
    assert_eq!(id[6] >> 4, 7, "version 7");
    assert_eq!(id[8] >> 6, 0b10, "RFC variant");
    // The domain accepts the bytes as an id of any type.
    let a = AssetId::from_bytes(id);
    assert_eq!(a.as_bytes(), id);
}

#[test]
fn ids_are_strictly_increasing_when_the_clock_stands_still_and_across_counter_overflow() {
    let (g, _) = gen_with(5_000);
    let mut prev = g.new_id();
    for _ in 0..20_000 {
        let next = g.new_id();
        assert!(next > prev, "{prev:?} then {next:?}");
        prev = next;
    }
    // More than 4096 ids in one millisecond: the timestamp moved ahead instead of repeating.
    assert!(ts(&prev) > 5_000);
}

#[test]
fn ids_stay_increasing_when_the_clock_jumps_backwards() {
    let (g, c) = gen_with(10_000);
    let a = g.new_id();
    c.0.store(3_000, Ordering::SeqCst); // clock set back by 7 seconds
    let b = g.new_id();
    assert!(b > a);
    assert_eq!(ts(&b), 10_000, "keeps the last timestamp and counts up");
    c.0.store(20_000, Ordering::SeqCst);
    let d = g.new_id();
    assert!(
        d > b && ts(&d) == 20_000,
        "follows the clock again once it passes"
    );
}

#[test]
fn a_negative_clock_value_is_clamped_to_zero() {
    let (g, _) = gen_with(-5);
    let id = g.new_id();
    assert_eq!(ts(&id), 0);
    assert_eq!(id[6] >> 4, 7);
}

#[test]
fn two_generators_in_the_same_millisecond_do_not_collide() {
    let c: Arc<dyn Clock> = Arc::new(Manual(AtomicI64::new(777)));
    let (a, b) = (UuidV7Generator::new(c.clone()), UuidV7Generator::new(c));
    let mut seen = HashSet::new();
    for _ in 0..2_000 {
        assert!(seen.insert(a.new_id()));
        assert!(seen.insert(b.new_id()), "the random part differs");
    }
}

#[test]
fn many_threads_never_produce_a_duplicate() {
    let g = Arc::new(UuidV7Generator::system());
    let all: Vec<[u8; 16]> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..8)
            .map(|_| {
                let g = g.clone();
                s.spawn(move || (0..20_000).map(|_| g.new_id()).collect::<Vec<_>>())
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    let set: HashSet<_> = all.iter().collect();
    assert_eq!(set.len(), all.len());
}

#[test]
fn the_system_clock_reads_current_time_and_does_not_run_backwards_in_a_short_span() {
    let c = SystemClock;
    let a = c.now_ms();
    let b = c.now_ms();
    // 2020-01-01 in milliseconds. Fails only on a machine whose clock is badly wrong.
    assert!(a > 1_577_836_800_000, "{a}");
    assert!(b >= a - 1_000);
}
