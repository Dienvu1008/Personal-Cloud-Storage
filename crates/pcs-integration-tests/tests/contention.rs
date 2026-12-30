//! HD-2 (M3.6): how the single SQLite writer and the single reader behave under engine load and
//! concurrent catalog reads. The small test checks correctness under concurrency. The ignored test
//! measures and prints numbers; run it in release (`--ignored --nocapture`). It decides C-8 (reader
//! pool) and K-5 (the `with_write` closure wrapper).
mod common;

use common::eng::*;
use pcs_application::transfer::*;
use pcs_domain::enums::Lifecycle;
use pcs_ports::*;
use pcs_testkit::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

type Work<'a> = &'a mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>;

#[derive(Clone, Copy)]
struct Sample {
    /// Entry of the call until the closure starts: waiting for the connection and `BEGIN`.
    wait: Duration,
    /// The closure itself.
    hold: Duration,
    /// After the closure: commit.
    tail: Duration,
}

/// Times every transaction. The numbers come from the call site, so they include the mutex wait.
struct Timed<'a> {
    inner: &'a dyn Store,
    reads: Mutex<Vec<Sample>>,
    writes: Mutex<Vec<Sample>>,
}
impl<'a> Timed<'a> {
    fn new(inner: &'a dyn Store) -> Self {
        Self {
            inner,
            reads: Mutex::default(),
            writes: Mutex::default(),
        }
    }
    fn run(
        sink: &Mutex<Vec<Sample>>,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
        call: &mut dyn FnMut(Work<'_>) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        let t0 = Instant::now();
        let (mut entered, mut left) = (None, None);
        let r = call(&mut |repos| {
            entered = Some(Instant::now());
            let r = f(repos);
            left = Some(Instant::now());
            r
        });
        let end = Instant::now();
        if let (Some(a), Some(b)) = (entered, left) {
            sink.lock().unwrap().push(Sample {
                wait: a - t0,
                hold: b - a,
                tail: end - b,
            });
        }
        r
    }
}
impl Store for Timed<'_> {
    fn read(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        Self::run(&self.reads, f, &mut |g| self.inner.read(g))
    }
    fn write(
        &self,
        f: &mut dyn FnMut(&dyn Repos) -> Result<(), RepoError>,
    ) -> Result<(), RepoError> {
        Self::run(&self.writes, f, &mut |g| self.inner.write(g))
    }
}

fn pct(v: &mut [Duration], p: f64) -> Duration {
    if v.is_empty() {
        return Duration::ZERO;
    }
    v.sort();
    v[(((v.len() - 1) as f64) * p).round() as usize]
}

fn line(label: &str, s: &[Sample], pick: fn(&Sample) -> Duration) -> String {
    let mut v: Vec<Duration> = s.iter().map(pick).collect();
    format!(
        "{label:<22} n={:<7} p50={:>8.0} us  p95={:>8.0} us  p99={:>8.0} us  max={:>9.0} us",
        v.len(),
        pct(&mut v, 0.50).as_secs_f64() * 1e6,
        pct(&mut v, 0.95).as_secs_f64() * 1e6,
        pct(&mut v, 0.99).as_secs_f64() * 1e6,
        pct(&mut v, 1.0).as_secs_f64() * 1e6,
    )
}

struct Report {
    reads: Vec<Sample>,
    writes: Vec<Sample>,
    wall: Duration,
    completed: usize,
}

/// `jobs` small uploads run by `workers` threads while `readers` threads read the catalog.
/// With `jobs == 0` the readers run a fixed number of reads on their own.
fn scenario(jobs: usize, workers: usize, readers: usize, reads_each: usize) -> Report {
    let w = fake_world();
    let ids: Vec<_> = (0..jobs)
        .map(|i| w.upload(&format!("f{i}.bin"), &data(16 * 1024, i as u8), 0))
        .collect();
    // One asset for the readers to look up.
    let probe = w.upload("probe.bin", &data(100, 1), 0);
    let probe_asset = w.job(probe).asset_id;
    let timed = Timed::new(&w.cat.store);
    let env = EngineEnv {
        store: &timed,
        clock: &w.clock,
        ids: &w.cat.ids,
        providers: &w.registry,
        files: &*w.files,
        platform: &w.platform,
        diag: &w.diag,
    };
    let stop = AtomicBool::new(false);
    let start = Instant::now();
    let mut completed = 0usize;
    std::thread::scope(|s| {
        let reader_threads: Vec<_> = (0..readers)
            .map(|_| {
                let (timed, stop) = (&timed, &stop);
                s.spawn(move || {
                    let mut n = 0;
                    while !stop.load(Ordering::Relaxed) && (jobs > 0 || n < reads_each) {
                        with_read(timed, |r| r.active_jobs()).unwrap();
                        with_read(timed, |r| r.get_asset(probe_asset)).unwrap();
                        n += 1;
                    }
                })
            })
            .collect();
        if jobs > 0 {
            // The probe job is not part of the measured load: leave it queued.
            for _ in 0..200 {
                let plan = w.engine.plan(&env).unwrap();
                let todo: Vec<_> = plan
                    .run
                    .iter()
                    .chain(&plan.settle)
                    .copied()
                    .filter(|j| *j != probe)
                    .collect();
                if todo.is_empty() {
                    break;
                }
                let futs: Vec<_> = todo
                    .iter()
                    .map(|j| w.engine.run_job(&env, *j, ctx()))
                    .collect();
                for r in run_bounded(workers, futs) {
                    r.unwrap();
                }
            }
            stop.store(true, Ordering::Relaxed);
        }
        for t in reader_threads {
            t.join().unwrap();
        }
    });
    let wall = start.elapsed();
    for id in &ids {
        if w.job(*id).lifecycle == Lifecycle::Completed {
            completed += 1;
        }
    }
    let reads = timed.reads.lock().unwrap().clone();
    let writes = timed.writes.lock().unwrap().clone();
    Report {
        reads,
        writes,
        wall,
        completed,
    }
}

#[test]
fn many_jobs_and_readers_at_once_all_complete_without_errors() {
    let r = scenario(24, 6, 3, 0);
    assert_eq!(r.completed, 24);
    assert!(!r.writes.is_empty() && !r.reads.is_empty());
}

#[test]
#[ignore = "measurement for HD-2; run in release with --nocapture"]
fn hd2_measure_read_waits_and_writer_queue_time() {
    println!("HD-2: SQLite, one writer connection and one reader connection, WAL, fake provider");
    println!("--- readers only (each read = active_jobs + get_asset)");
    for readers in [1usize, 4, 16] {
        let r = scenario(0, 1, readers, 3000);
        println!(
            "readers={readers:<2} wall={:.2}s {}",
            r.wall.as_secs_f64(),
            line("read wait", &r.reads, |s| s.wait)
        );
        println!("{}", line("read hold", &r.reads, |s| s.hold));
    }
    println!("--- engine only: 400 uploads of 16 KiB");
    for workers in [1usize, 8, 32] {
        let r = scenario(400, workers, 0, 0);
        println!(
            "workers={workers:<2} wall={:.2}s completed={} ({:.0} jobs/s)",
            r.wall.as_secs_f64(),
            r.completed,
            r.completed as f64 / r.wall.as_secs_f64()
        );
        println!("{}", line("write wait", &r.writes, |s| s.wait));
        println!("{}", line("write hold", &r.writes, |s| s.hold));
        println!("{}", line("write commit", &r.writes, |s| s.tail));
        println!("{}", line("read wait (engine)", &r.reads, |s| s.wait));
    }
    println!("--- engine + readers: 400 uploads, 8 workers");
    for readers in [1usize, 4, 16] {
        let r = scenario(400, 8, readers, 0);
        println!(
            "readers={readers:<2} wall={:.2}s completed={} ({:.0} jobs/s)",
            r.wall.as_secs_f64(),
            r.completed,
            r.completed as f64 / r.wall.as_secs_f64()
        );
        let (mut a, mut b) = (r.reads.clone(), Vec::new());
        // The engine's own reads are in the same sink: report all reads, then writes.
        b.append(&mut a);
        println!("{}", line("read wait (all)", &b, |s| s.wait));
        println!("{}", line("read hold (all)", &b, |s| s.hold));
        println!("{}", line("write wait", &r.writes, |s| s.wait));
        println!("{}", line("write hold", &r.writes, |s| s.hold));
        println!("{}", line("write commit", &r.writes, |s| s.tail));
    }
}

/// K-5: what the `with_write` closure wrapper costs next to a direct `Store::write` call.
#[test]
#[ignore = "measurement for HD-2 / K-5; run in release with --nocapture"]
fn k5_the_closure_wrapper_costs_nothing_measurable() {
    let w = fake_world();
    let n = 20_000;
    let t = Instant::now();
    for _ in 0..n {
        w.cat
            .store
            .read(&mut |r| r.active_jobs().map(|_| ()))
            .unwrap();
    }
    let direct = t.elapsed();
    let t = Instant::now();
    for _ in 0..n {
        with_read(&w.cat.store, |r| r.active_jobs()).unwrap();
    }
    let wrapped = t.elapsed();
    println!(
        "K-5: direct Store::read {:.2} us/call, with_read {:.2} us/call, difference {:.3} us/call",
        direct.as_secs_f64() * 1e6 / n as f64,
        wrapped.as_secs_f64() * 1e6 / n as f64,
        (wrapped.as_secs_f64() - direct.as_secs_f64()) * 1e6 / n as f64
    );
}
