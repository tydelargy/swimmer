//! Benchmarks comparing swimmer against std::sync::Mutex and parking_lot::RwLock.
//!
//! # Controlling scale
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
//! ## Existing groups
//!
//! - `baseline_write_single_threaded`      — write latency, no readers
//! - `baseline_read_single_threaded`       — read latency, no writer
//! - `writer_throughput_N_readers`         — writer ns/op while N readers spin (1/2/4/8/16/32)
//! - `reader_throughput_concurrent_writer` — reader ns/op while 1 writer spins at full speed
//!
//! ## New groups
//!
//! - `write_rate_impact_Xhz`        — swimmer read()/read_fresh() latency at 4 write rates
//!                                    (100 Hz, 1 kHz, 100 kHz, full-speed). Shows how reader
//!                                    cost changes as the writer gets faster.
//! - `reader_throughput_1khz_writer` — swimmer/mutex/rwlock reader latency while writer runs
//!                                    at a realistic 1 kHz rate instead of flat-out.
//! - `realistic_read_rates`          — swimmer read() latency when the caller polls at 1 kHz,
//!                                    100 Hz, and 20 Hz while a 1 kHz writer runs in the
//!                                    background. Measures only the read() call itself, not
//!                                    the inter-poll wait.
//! - `payload_NB`                    — swimmer write/read/write-under-readers for T sizes
//!                                    8 B through 256 B. Shows where copy cost overtakes
//!                                    atomic overhead.

use std::{
    hint::{self, black_box},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant},
};

use criterion::{Criterion, criterion_group, criterion_main};
use parking_lot::RwLock;

// ── Shared data type ──────────────────────────────────────────────────────────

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

// ── Shared helpers ────────────────────────────────────────────────────────────

/// Spin-busy-wait until `target`. Used in rate-limited benchmarks to achieve
/// sub-millisecond precision without OS scheduler jitter.
#[inline]
fn spin_until(target: Instant) {
    while Instant::now() < target {
        hint::spin_loop();
    }
}

// ── 1. Baseline write latency (single-threaded, no readers) ───────────────────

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
// N reader threads spin at full speed. We measure only the writer's ns/op.
// Now covers 1–32 readers; the plain-store design should be flat.

fn writer_throughput_under_readers(c: &mut Criterion, num_readers: usize) {
    let group_name = format!("writer_throughput_{num_readers}_readers");
    let mut group = c.benchmark_group(&group_name);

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

fn writer_throughput_1_reader(c: &mut Criterion)   { writer_throughput_under_readers(c, 1);  }
fn writer_throughput_2_readers(c: &mut Criterion)  { writer_throughput_under_readers(c, 2);  }
fn writer_throughput_4_readers(c: &mut Criterion)  { writer_throughput_under_readers(c, 4);  }
fn writer_throughput_8_readers(c: &mut Criterion)  { writer_throughput_under_readers(c, 8);  }
fn writer_throughput_16_readers(c: &mut Criterion) { writer_throughput_under_readers(c, 16); }
fn writer_throughput_32_readers(c: &mut Criterion) { writer_throughput_under_readers(c, 32); }

// ── 4. Reader throughput under 1 concurrent full-speed writer ─────────────────
//
// One writer spins flat-out. Measures reader ns/op for each primitive.

fn reader_throughput_concurrent_writer(c: &mut Criterion) {
    let mut group = c.benchmark_group("reader_throughput_concurrent_writer");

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
            for _ in 0..iters { black_box(r.read()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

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
            for _ in 0..iters { black_box(r.read_fresh()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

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
            for _ in 0..iters { black_box(*data.lock().unwrap()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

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
            for _ in 0..iters { black_box(*data.read()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.finish();
}

// ── 5. Write-rate impact on reader latency ────────────────────────────────────
//
// Measures swimmer read() and read_fresh() latency while a background writer
// publishes at a fixed rate (100 Hz, 1 kHz, 100 kHz, full-speed). The tight-loop
// reader calls as fast as it can; the reported ns/op is the raw read call cost at
// each writer rate.
//
// At low write rates the seq is almost always even — reads take the fresh-snapshot
// path every time. As the write rate rises, the reader increasingly catches an
// odd seq and returns the cached value (the even faster path). At full speed the
// writer dominates the seq cache line.

fn write_rate_impact_impl(c: &mut Criterion, label: &str, interval: Option<Duration>) {
    let mut group = c.benchmark_group(format!("write_rate_impact_{label}"));

    group.bench_function("swimmer_read", |b| {
        b.iter_custom(|iters| {
            let (mut w, mut r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    if let Some(iv) = interval { spin_until(next); next += iv; }
                    w.write(Sensor::new(i));
                    i = i.wrapping_add(1);
                }
            });
            let start = Instant::now();
            for _ in 0..iters { black_box(r.read()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.bench_function("swimmer_read_fresh", |b| {
        b.iter_custom(|iters| {
            let (mut w, mut r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    if let Some(iv) = interval { spin_until(next); next += iv; }
                    w.write(Sensor::new(i));
                    i = i.wrapping_add(1);
                }
            });
            let start = Instant::now();
            for _ in 0..iters { black_box(r.read_fresh()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.finish();
}

fn write_rate_impact_100hz(c: &mut Criterion) {
    write_rate_impact_impl(c, "100hz", Some(Duration::from_millis(10)));
}
fn write_rate_impact_1khz(c: &mut Criterion) {
    write_rate_impact_impl(c, "1khz", Some(Duration::from_millis(1)));
}
fn write_rate_impact_100khz(c: &mut Criterion) {
    write_rate_impact_impl(c, "100khz", Some(Duration::from_micros(10)));
}
fn write_rate_impact_fullspeed(c: &mut Criterion) {
    write_rate_impact_impl(c, "fullspeed", None);
}

// ── 6. Reader throughput at a realistic 1 kHz write rate ──────────────────────
//
// All three primitives compared with the writer producing 1000 updates/sec — a
// typical sensor or control-loop rate. Contrast with group 4 (full-speed writer)
// to see how much the write rate affects each primitive's reader performance.

fn reader_throughput_1khz_writer(c: &mut Criterion) {
    let mut group = c.benchmark_group("reader_throughput_1khz_writer");
    let write_interval = Duration::from_millis(1);

    group.bench_function("swimmer_read", |b| {
        b.iter_custom(|iters| {
            let (mut w, mut r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    spin_until(next);
                    w.write(Sensor::new(i));
                    i = i.wrapping_add(1);
                    next += write_interval;
                }
            });
            let start = Instant::now();
            for _ in 0..iters { black_box(r.read()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.bench_function("std_mutex", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(Mutex::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));
            let data_w = data.clone();
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    spin_until(next);
                    *data_w.lock().unwrap() = Sensor::new(i);
                    i = i.wrapping_add(1);
                    next += write_interval;
                }
            });
            let start = Instant::now();
            for _ in 0..iters { black_box(*data.lock().unwrap()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.bench_function("parking_lot_rwlock", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(RwLock::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));
            let data_w = data.clone();
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    spin_until(next);
                    *data_w.write() = Sensor::new(i);
                    i = i.wrapping_add(1);
                    next += write_interval;
                }
            });
            let start = Instant::now();
            for _ in 0..iters { black_box(*data.read()); }
            let elapsed = start.elapsed();
            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            elapsed
        });
    });

    group.finish();
}

// ── 7. Realistic read rates with a 1 kHz writer ───────────────────────────────
//
// Models the real sensor pipeline scenario: writer at 1 kHz, readers polling at
// 1 kHz, 100 Hz, and 20 Hz. Each iteration spin-waits until its scheduled read
// time, then measures ONLY the read() call. The reported ns/op is the read()
// call latency — not the inter-poll interval.
//
// At 100 Hz the reader misses ~10 writes per call; at 20 Hz it misses ~50. Both
// cases still show sub-nanosecond stale-return or ~2 ns fresh-snapshot latency
// because read() cost is invariant to how long ago the last call was made.
//
// Sample size is small because each iteration includes a real time-wait.

fn realistic_read_rates_impl(c: &mut Criterion, label: &str, read_interval: Duration) {
    let mut group = c.benchmark_group(format!("realistic_read_rates_{label}"));
    // Each iteration includes a real spin-wait; keep sample count low to avoid
    // multi-minute runs, especially at 20 Hz (50 ms per iteration).
    group.sample_size(20);

    let write_interval = Duration::from_millis(1); // 1 kHz writer

    // Cap iterations so criterion doesn't ask for millions of 50 ms waits.
    // We scale the returned Duration to represent `iters` fictitious iterations.
    let max_iters: u64 = {
        let read_ns = read_interval.as_nanos() as u64;
        // Allow at most ~1 second of spin-wait per sample
        (1_000_000_000 / read_ns).max(5)
    };

    group.bench_function("swimmer_read", |b| {
        b.iter_custom(|iters| {
            let (mut w, mut r) = swimmer::new(Sensor::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    spin_until(next);
                    w.write(Sensor::new(i));
                    i = i.wrapping_add(1);
                    next += write_interval;
                }
            });

            let actual = iters.min(max_iters);
            let mut total = Duration::ZERO;
            let mut next_read = Instant::now() + read_interval;

            for _ in 0..actual {
                spin_until(next_read);
                let t0 = Instant::now();
                black_box(r.read());
                total += t0.elapsed();
                next_read += read_interval;
            }

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();

            // Scale so criterion sees a sensible ns/op for `iters` iterations.
            Duration::from_nanos(total.as_nanos() as u64 / actual.max(1) * iters)
        });
    });

    group.bench_function("std_mutex", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(Mutex::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));
            let data_w = data.clone();
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    spin_until(next);
                    *data_w.lock().unwrap() = Sensor::new(i);
                    i = i.wrapping_add(1);
                    next += write_interval;
                }
            });

            let actual = iters.min(max_iters);
            let mut total = Duration::ZERO;
            let mut next_read = Instant::now() + read_interval;

            for _ in 0..actual {
                spin_until(next_read);
                let t0 = Instant::now();
                black_box(*data.lock().unwrap());
                total += t0.elapsed();
                next_read += read_interval;
            }

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            Duration::from_nanos(total.as_nanos() as u64 / actual.max(1) * iters)
        });
    });

    group.bench_function("parking_lot_rwlock", |b| {
        b.iter_custom(|iters| {
            let data = Arc::new(RwLock::new(Sensor::new(0)));
            let stop = Arc::new(AtomicBool::new(false));
            let data_w = data.clone();
            let stop_w = stop.clone();
            let writer = thread::spawn(move || {
                let mut i = 0u64;
                let mut next = Instant::now();
                while !stop_w.load(Ordering::Relaxed) {
                    spin_until(next);
                    *data_w.write() = Sensor::new(i);
                    i = i.wrapping_add(1);
                    next += write_interval;
                }
            });

            let actual = iters.min(max_iters);
            let mut total = Duration::ZERO;
            let mut next_read = Instant::now() + read_interval;

            for _ in 0..actual {
                spin_until(next_read);
                let t0 = Instant::now();
                black_box(*data.read());
                total += t0.elapsed();
                next_read += read_interval;
            }

            stop.store(true, Ordering::Relaxed);
            writer.join().unwrap();
            Duration::from_nanos(total.as_nanos() as u64 / actual.max(1) * iters)
        });
    });

    group.finish();
}

fn realistic_read_1khz(c: &mut Criterion) {
    realistic_read_rates_impl(c, "1khz",  Duration::from_millis(1));
}
fn realistic_read_100hz(c: &mut Criterion) {
    realistic_read_rates_impl(c, "100hz", Duration::from_millis(10));
}
fn realistic_read_20hz(c: &mut Criterion) {
    realistic_read_rates_impl(c, "20hz",  Duration::from_millis(50));
}

// ── 8. Payload size scaling ───────────────────────────────────────────────────
//
// Measures swimmer write/read latency as T grows from 8 B (one u64) to 256 B
// (four cache lines). Also includes write latency under 4 spinning readers to
// show how copy cost interacts with reader pressure as T scales.
//
// Swimmer only — this characterises the library's own overhead curve, not a
// competition benchmark.

fn payload_size_bench<const N: usize>(c: &mut Criterion) {
    let bytes = N * 8;
    let mut group = c.benchmark_group(format!("payload_{bytes}B"));

    group.bench_function("write", |b| {
        let (mut w, _r) = swimmer::new([0u64; N]);
        let mut i = 0u64;
        b.iter(|| {
            let mut payload = [i; N];
            payload[N - 1] = i; // defeat constant-folding
            w.write(black_box(payload));
            i = i.wrapping_add(1);
        });
    });

    group.bench_function("read", |b| {
        let (mut w, mut r) = swimmer::new([0u64; N]);
        w.write([42u64; N]);
        b.iter(|| {
            black_box(r.read());
        });
    });

    group.bench_function("write_4_readers", |b| {
        b.iter_custom(|iters| {
            let (mut w, r) = swimmer::new([0u64; N]);
            let stop = Arc::new(AtomicBool::new(false));

            let readers: Vec<_> = (0..4)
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
                let mut payload = [i; N];
                payload[N - 1] = i;
                w.write(black_box(payload));
            }
            let elapsed = start.elapsed();

            stop.store(true, Ordering::Relaxed);
            for h in readers { h.join().unwrap(); }
            elapsed
        });
    });

    group.finish();
}

fn payload_8b(c: &mut Criterion)   { payload_size_bench::<1>(c);  }
fn payload_16b(c: &mut Criterion)  { payload_size_bench::<2>(c);  }
fn payload_32b(c: &mut Criterion)  { payload_size_bench::<4>(c);  }
fn payload_64b(c: &mut Criterion)  { payload_size_bench::<8>(c);  }
fn payload_128b(c: &mut Criterion) { payload_size_bench::<16>(c); }
fn payload_256b(c: &mut Criterion) { payload_size_bench::<32>(c); }

// ── criterion wiring ──────────────────────────────────────────────────────────

criterion_group!(
    benches,
    // Baselines
    baseline_write_single_threaded,
    baseline_read_single_threaded,
    // Writer throughput scaling (1–32 readers)
    writer_throughput_1_reader,
    writer_throughput_2_readers,
    writer_throughput_4_readers,
    writer_throughput_8_readers,
    writer_throughput_16_readers,
    writer_throughput_32_readers,
    // Reader throughput: full-speed writer
    reader_throughput_concurrent_writer,
    // Write-rate impact on reader latency
    write_rate_impact_100hz,
    write_rate_impact_1khz,
    write_rate_impact_100khz,
    write_rate_impact_fullspeed,
    // Reader throughput: realistic 1 kHz writer vs all primitives
    reader_throughput_1khz_writer,
    // Realistic polling rates with 1 kHz writer
    realistic_read_1khz,
    realistic_read_100hz,
    realistic_read_20hz,
    // Payload size scaling
    payload_8b,
    payload_16b,
    payload_32b,
    payload_64b,
    payload_128b,
    payload_256b,
);
criterion_main!(benches);
