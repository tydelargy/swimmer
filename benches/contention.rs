//! Benchmarks comparing swimmer against std::sync::Mutex and parking_lot::RwLock.
//!
//! # Controlling scale
//!
//! criterion's `--measurement-time` flag controls how many total operations
//! are collected per benchmark group (the default is 5 seconds of measurement):
//!
//! ```
//! # ~50k–100k total ops (quick smoke run)
//! cargo bench --bench contention -- --measurement-time 0.5
//!
//! # ~1M total ops (default)
//! cargo bench --bench contention
//!
//! # ~2M+ total ops (higher statistical confidence)
//! cargo bench --bench contention -- --measurement-time 20
//! ```
//!
//! # Benchmark groups
//!
//! - `baseline_write_single_threaded` — write latency, no concurrent readers
//! - `baseline_read_single_threaded`  — read latency, no concurrent writer
//! - `writer_throughput_N_readers`    — writer ns/op while N readers spin (KEY)
//! - `reader_throughput_concurrent_writer` — reader ns/op while 1 writer spins

use std::{
    hint::black_box,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::Instant,
};

use criterion::{Criterion, criterion_group, criterion_main};
use parking_lot::RwLock;

// ── Shared data type ──────────────────────────────────────────────────────────

/// 16-byte sensor reading — fits in one cache-line slot, T: Copy.
/// `seq` field ensures each write produces a distinct value so the compiler
/// cannot constant-fold or dead-code-eliminate the store.
#[derive(Copy, Clone)]
#[allow(dead_code)]
struct Sensor {
    x:   f32,
    y:   f32,
    z:   f32,
    seq: u32,
}

impl Sensor {
    fn new(i: u64) -> Self {
        Self { x: i as f32, y: i as f32 * 0.5, z: i as f32 * 0.25, seq: i as u32 }
    }
}

// ── 1. Baseline write latency (single-threaded, no readers) ───────────────────
//
// Measures the raw cost of one write. No concurrent activity; establishes the
// floor each implementation can achieve.

fn baseline_write_single_threaded(c: &mut Criterion) {
    let mut group = c.benchmark_group("baseline_write_single_threaded");

    group.bench_function("swimmer", |b| {
        let (mut w, _r) = swimmer::new(Sensor::new(0));
        let mut i = 0u64;
        b.iter(|| {
            w.write(black_box(Sensor::new(i)));
            i += 1;
        });
    });

    group.bench_function("std_mutex", |b| {
        let m = Mutex::new(Sensor::new(0));
        let mut i = 0u64;
        b.iter(|| {
            *m.lock().unwrap() = black_box(Sensor::new(i));
            i += 1;
        });
    });

    group.bench_function("parking_lot_rwlock", |b| {
        let rw = RwLock::new(Sensor::new(0));
        let mut i = 0u64;
        b.iter(|| {
            *rw.write() = black_box(Sensor::new(i));
            i += 1;
        });
    });

    group.finish();
}

// ── 2. Baseline read latency (single-threaded, no writer) ─────────────────────
//
// Measures the raw cost of one read. Cache is warm and the seq is always even,
// so swimmer takes the fast path every time.

fn baseline_read_single_threaded(c: &mut Criterion) {
    let mut group = c.benchmark_group("baseline_read_single_threaded");

    group.bench_function("swimmer", |b| {
        let (mut w, mut r) = swimmer::new(Sensor::new(0));
        w.write(Sensor::new(42));
        b.iter(|| {
            black_box(r.read());
        });
    });

    group.bench_function("std_mutex", |b| {
        let m = Mutex::new(Sensor::new(42));
        b.iter(|| {
            black_box(*m.lock().unwrap());
        });
    });

    group.bench_function("parking_lot_rwlock", |b| {
        let rw = RwLock::new(Sensor::new(42));
        b.iter(|| {
            black_box(*rw.read());
        });
    });

    group.finish();
}

// ── 3. Writer throughput under N concurrent readers ───────────────────────────
//
// N reader threads loop at full speed. We measure only the writer's ns/op.
// This is the primary indicator of "how much does reader activity hurt the
// writer?" — swimmer's zero-contention design should show its advantage as N
// grows.
//
// Fairness notes:
// - All implementations use identical thread counts and loop patterns.
// - Readers use black_box() to prevent dead-code elimination.
// - A Relaxed AtomicBool stop flag is used (lowest overhead; readers spend
//   maximum time on the actual read operation).
// - threads are spawned once per criterion sample (iter_custom); the ~200µs
//   spawn+join overhead is dwarfed by the measurement window.

fn writer_throughput_under_readers(c: &mut Criterion, num_readers: usize) {
    let group_name = format!("writer_throughput_{num_readers}_readers");
    let mut group = c.benchmark_group(&group_name);

    // ── swimmer ───────────────────────────────────────────────────────────────
    group.bench_function("swimmer", |b| {
        b.iter_custom(|iters| {
            let (mut w, r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));

            let readers: Vec<_> = (0..num_readers)
                .map(|_| {
                    let mut rc = r.clone();
                    let stop = stop.clone();
                    thread::spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            black_box(rc.read());
                        }
                    })
                })
                .collect();

            let start = Instant::now();
            for i in 0..iters {
                w.write(black_box(Sensor::new(i)));
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            for h in readers { h.join().unwrap(); }
            elapsed
        });
    });

    // ── std::sync::Mutex ──────────────────────────────────────────────────────
    group.bench_function("std_mutex", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(Mutex::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));

            let readers: Vec<_> = (0..num_readers)
                .map(|_| {
                    let data = data.clone();
                    let stop = stop.clone();
                    thread::spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            black_box(*data.lock().unwrap());
                        }
                    })
                })
                .collect();

            let start = Instant::now();
            for i in 0..iters {
                *data.lock().unwrap() = black_box(Sensor::new(i));
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            for h in readers { h.join().unwrap(); }
            elapsed
        });
    });

    // ── parking_lot::RwLock ───────────────────────────────────────────────────
    // Note: the write lock must wait for all concurrent read locks to be
    // released before it can be acquired, so the writer is penalised by each
    // reader's lock/unlock cycle.
    group.bench_function("parking_lot_rwlock", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(RwLock::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));

            let readers: Vec<_> = (0..num_readers)
                .map(|_| {
                    let data = data.clone();
                    let stop = stop.clone();
                    thread::spawn(move || {
                        while !stop.load(Ordering::Relaxed) {
                            black_box(*data.read());
                        }
                    })
                })
                .collect();

            let start = Instant::now();
            for i in 0..iters {
                *data.write() = black_box(Sensor::new(i));
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            for h in readers { h.join().unwrap(); }
            elapsed
        });
    });

    group.finish();
}

fn writer_throughput_1_reader(c: &mut Criterion)  { writer_throughput_under_readers(c, 1); }
fn writer_throughput_2_readers(c: &mut Criterion) { writer_throughput_under_readers(c, 2); }
fn writer_throughput_4_readers(c: &mut Criterion) { writer_throughput_under_readers(c, 4); }
fn writer_throughput_8_readers(c: &mut Criterion) { writer_throughput_under_readers(c, 8); }

// ── 4. Reader throughput under 1 concurrent writer ────────────────────────────
//
// One writer loops at full speed. We measure the reader's ns/op.
//
// swimmer is measured in two modes:
// - `swimmer_read`       — read() returns immediately, may be stale
//   (swimmer's unique capability; the cheapest possible read path)
// - `swimmer_read_fresh` — read_fresh() spins until a clean snapshot,
//   semantically equivalent to what Mutex and RwLock always provide

fn reader_throughput_concurrent_writer(c: &mut Criterion) {
    let mut group = c.benchmark_group("reader_throughput_concurrent_writer");

    // ── swimmer non-blocking (possibly stale) ─────────────────────────────────
    group.bench_function("swimmer_read", |b| {
        b.iter_custom(|iters| {
            let (mut w, mut r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));

            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                while !stop_w.load(Ordering::Relaxed) {
                    w.write(Sensor::new(i));
                    i = i.wrapping_add(1);
                }
            });

            let start = Instant::now();
            for _ in 0..iters {
                black_box(r.read());
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    // ── swimmer blocking-fresh (spins until clean snapshot) ───────────────────
    group.bench_function("swimmer_read_fresh", |b| {
        b.iter_custom(|iters| {
            let (mut w, mut r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));

            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                while !stop_w.load(Ordering::Relaxed) {
                    w.write(Sensor::new(i));
                    i = i.wrapping_add(1);
                }
            });

            let start = Instant::now();
            for _ in 0..iters {
                black_box(r.read_fresh());
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    // ── std::sync::Mutex ──────────────────────────────────────────────────────
    group.bench_function("std_mutex", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(Mutex::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));

            let data_w = data.clone();
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                while !stop_w.load(Ordering::Relaxed) {
                    *data_w.lock().unwrap() = Sensor::new(i);
                    i = i.wrapping_add(1);
                }
            });

            let start = Instant::now();
            for _ in 0..iters {
                black_box(*data.lock().unwrap());
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    // ── parking_lot::RwLock ───────────────────────────────────────────────────
    group.bench_function("parking_lot_rwlock", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(RwLock::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));

            let data_w = data.clone();
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                while !stop_w.load(Ordering::Relaxed) {
                    *data_w.write() = Sensor::new(i);
                    i = i.wrapping_add(1);
                }
            });

            let start = Instant::now();
            for _ in 0..iters {
                black_box(*data.read());
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.finish();
}

// ── criterion wiring ──────────────────────────────────────────────────────────

criterion_group!(
    benches,
    baseline_write_single_threaded,
    baseline_read_single_threaded,
    writer_throughput_1_reader,
    writer_throughput_2_readers,
    writer_throughput_4_readers,
    writer_throughput_8_readers,
    reader_throughput_concurrent_writer,
);
criterion_main!(benches);
