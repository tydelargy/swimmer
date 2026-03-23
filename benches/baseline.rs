//! Single-threaded baseline benchmarks — no contention, no concurrent access.
//!
//! # Groups
//!
//! - `baseline_write_single_threaded` — write latency with no readers present
//! - `baseline_read_single_threaded`  — read latency with no concurrent writer
//!
//! # Run
//!
//! ```bash
//! cargo bench --bench baseline
//! cargo bench --bench baseline -- --measurement-time 20  # higher confidence
//! ```

use std::sync::Mutex;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use parking_lot::RwLock;

#[derive(Copy, Clone)]
#[allow(dead_code)]
struct Sensor {
    x: f32,
    y: f32,
    z: f32,
    seq: u32,
}

impl Sensor {
    fn new(i: u64) -> Self {
        Self { x: i as f32, y: i as f32 * 0.5, z: i as f32 * 0.25, seq: i as u32 }
    }
}

// ── 1. Write latency, no readers ──────────────────────────────────────────────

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

// ── 2. Read latency, no writer ────────────────────────────────────────────────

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

criterion_group!(benches, baseline_write_single_threaded, baseline_read_single_threaded);
criterion_main!(benches);
