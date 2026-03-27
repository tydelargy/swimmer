//! Concurrent-access benchmarks — wall-clock throughput and latency via Criterion.
//!
//! Wall-clock time is the correct metric here: cache-coherence effects, bus
//! saturation, and OS scheduling noise are exactly what we're measuring. iai-callgrind
//! (instruction counts) is used for single-threaded baselines; this file covers everything
//! that requires real concurrent activity.
//!
//! # Groups
//!
//! ## Writer throughput under N spinning readers (`writer_throughput_N_readers`)
//! N readers call `read()` at full speed. Measures writer ns/op at N = 1, 2, 4, 8, 16, 32.
//! The plain-store design should be nearly flat across N; a steep rise indicates
//! cache-coherence pressure on the seq cache line.
//!
//! ## Reader throughput with a full-speed writer (`reader_throughput_concurrent_writer`)
//! One writer publishes as fast as it can. Measures reader ns/op for
//! `swimmer::read()`, `swimmer::read_fresh()`, `std_mutex`, and `parking_lot_rwlock`.
//!
//! ## Reader throughput with a 1 kHz writer (`reader_throughput_1khz_writer`)
//! Same as above but the writer is throttled to a realistic sensor-loop rate.
//!
//! ## Write-rate impact on reader latency (`write_rate_impact_*`)
//! Reader tight-loops while writer publishes at 100 Hz / 1 kHz / 100 kHz / full-speed.
//! Shows how `read()` / `read_fresh()` cost changes as write pressure increases.
//!
//! ## Realistic polling rates (`realistic_read_rates_*`)
//! Writer at 1 kHz; reader polls at 1 kHz / 100 Hz / 20 Hz.
//! Measures only the `read()` call; the inter-poll wait is excluded.
//!
//! ## Payload contention (`payload_write_4_readers_*`)
//! Writer latency at payload sizes 8 B–256 B under 4 spinning readers.
//! Complements the iai-callgrind payload benches (single-threaded instruction counts).
//!
//! # Run
//!
//! ```bash
//! cargo bench --bench contention
//! cargo bench --bench contention -- writer_throughput      # throughput groups only
//! cargo bench --bench contention -- write_rate_impact      # write-rate groups only
//! cargo bench --bench contention -- writer_throughput_32   # single group
//! ```

use std::{
    hint::{self, black_box},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    thread,
    time::{Duration, Instant},
};

use criterion::{Criterion, criterion_group, criterion_main};
use parking_lot::RwLock;

// ── Shared types and helpers ──────────────────────────────────────────────────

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

/// Spin-busy-wait until `target`. Used in rate-limited benchmarks to achieve
/// sub-millisecond precision without OS scheduler jitter.
#[inline]
fn spin_until(target: Instant) {
    while Instant::now() < target {
        hint::spin_loop();
    }
}

// ── 1. Writer throughput under N concurrent readers ───────────────────────────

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

// ── 2. Reader throughput under 1 concurrent full-speed writer ─────────────────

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

// ── 3. Write-rate impact on reader latency ────────────────────────────────────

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

// ── 4. Reader throughput at a realistic 1 kHz write rate ──────────────────────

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

// ── 5. Realistic polling rates with a 1 kHz writer ───────────────────────────

fn realistic_read_rates_impl(c: &mut Criterion, label: &str, read_interval: Duration) {
    let mut group = c.benchmark_group(format!("realistic_read_rates_{label}"));
    group.sample_size(20);

    let write_interval = Duration::from_millis(1);
    let max_iters: u64 = {
        let read_ns = read_interval.as_nanos() as u64;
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

// ── 6. Payload size scaling under 4 readers ───────────────────────────────────
//
// Writer latency at payload sizes 8 B–256 B under 4 spinning readers.
// Complements the iai-callgrind payload benches which measure single-threaded
// instruction counts for write and read in isolation.

fn payload_contention_bench<const N: usize>(c: &mut Criterion) {
    let bytes = N * 8;
    let mut group = c.benchmark_group(format!("payload_write_4_readers_{bytes}B"));

    group.bench_function("swimmer", |b| {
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

fn payload_8b(c: &mut Criterion)   { payload_contention_bench::<1>(c);  }
fn payload_16b(c: &mut Criterion)  { payload_contention_bench::<2>(c);  }
fn payload_32b(c: &mut Criterion)  { payload_contention_bench::<4>(c);  }
fn payload_64b(c: &mut Criterion)  { payload_contention_bench::<8>(c);  }
fn payload_128b(c: &mut Criterion) { payload_contention_bench::<16>(c); }
fn payload_256b(c: &mut Criterion) { payload_contention_bench::<32>(c); }

// ── Criterion wiring ──────────────────────────────────────────────────────────

criterion_group!(
    benches,
    // Writer throughput scaling (1–32 readers)
    writer_throughput_1_reader,
    writer_throughput_2_readers,
    writer_throughput_4_readers,
    writer_throughput_8_readers,
    writer_throughput_16_readers,
    writer_throughput_32_readers,
    // Reader throughput under concurrent writer
    reader_throughput_concurrent_writer,
    // Write-rate impact on reader latency
    write_rate_impact_100hz,
    write_rate_impact_1khz,
    write_rate_impact_100khz,
    write_rate_impact_fullspeed,
    // Reader throughput: realistic 1 kHz writer
    reader_throughput_1khz_writer,
    // Realistic polling rates
    realistic_read_1khz,
    realistic_read_100hz,
    realistic_read_20hz,
    // Payload write latency under 4 readers
    payload_8b,
    payload_16b,
    payload_32b,
    payload_64b,
    payload_128b,
    payload_256b,
);
criterion_main!(benches);
