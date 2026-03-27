//! Single-threaded baseline benchmarks — instruction counts + cache metrics via iai-callgrind.
//!
//! Two variants for each operation, serving different purposes:
//!
//! **Cold groups** (`write_group`, `read_group`) allocate a fresh channel/lock and make
//! a single first access. The seq and data cache lines start in RAM, causing 2–4 RAM hits
//! per benchmark. These are the **regression baseline**: absolute numbers are stable and
//! deterministic; any future change in instruction count shows up as a delta.
//!
//! **Hot groups** (`write_group_hot`, `read_group_hot`) pre-warm the relevant cache lines
//! in setup before the benchmark runs. RAM hits drop to 0 and Estimated Cycles reflects
//! the steady-state hot-path cost — the scenario swimmer is designed for (a channel that
//! has been in continuous use). These are the **performance comparison**: numbers here are
//! representative of real-world latency at high write/read rates.
//!
//! Note: true cache-coherence contention (MESI S→I invalidations, bus traffic under N
//! concurrent readers) cannot be shown here. Callgrind is a single-core simulator. That
//! measurement is in `benches/contention.rs` (Criterion, wall-clock).
//!
//! # Groups
//!
//! - `write_group`     — cold write: swimmer vs Mutex vs RwLock
//! - `read_group`      — cold read:  swimmer vs Mutex vs RwLock
//! - `write_group_hot` — hot write:  swimmer vs Mutex vs RwLock
//! - `read_group_hot`  — hot read:   swimmer vs Mutex vs RwLock
//!
//! # Run
//!
//! ```bash
//! cargo bench --bench baseline
//! ```
//!
//! Requires `valgrind >= 3.20` and `cargo install iai-callgrind-runner`.

use iai_callgrind::{library_benchmark, library_benchmark_group, main};
use parking_lot::RwLock;
use std::{hint::black_box, sync::Mutex};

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

// ── Write setups ──────────────────────────────────────────────────────────────

fn setup_swimmer_write() -> swimmer::Writer<Sensor> {
    swimmer::new(Sensor::new(0)).0
}

fn setup_mutex_write() -> Mutex<Sensor> {
    Mutex::new(Sensor::new(0))
}

fn setup_rwlock_write() -> RwLock<Sensor> {
    RwLock::new(Sensor::new(0))
}

// ── Write benchmarks ──────────────────────────────────────────────────────────

#[library_benchmark]
#[bench::run(setup = setup_swimmer_write)]
fn bench_write_swimmer(mut w: swimmer::Writer<Sensor>) {
    black_box(w.write(black_box(Sensor::new(1))));
}

#[library_benchmark]
#[bench::run(setup = setup_mutex_write)]
fn bench_write_mutex(m: Mutex<Sensor>) {
    *m.lock().unwrap() = black_box(Sensor::new(1));
}

#[library_benchmark]
#[bench::run(setup = setup_rwlock_write)]
fn bench_write_rwlock(rw: RwLock<Sensor>) {
    *rw.write() = black_box(Sensor::new(1));
}

// ── Read setups ───────────────────────────────────────────────────────────────

fn setup_swimmer_read() -> swimmer::Reader<Sensor> {
    let (mut w, r) = swimmer::new(Sensor::new(0));
    w.write(Sensor::new(42));
    r
}

fn setup_mutex_read() -> Mutex<Sensor> {
    Mutex::new(Sensor::new(42))
}

fn setup_rwlock_read() -> RwLock<Sensor> {
    RwLock::new(Sensor::new(42))
}

// ── Read benchmarks ───────────────────────────────────────────────────────────

#[library_benchmark]
#[bench::run(setup = setup_swimmer_read)]
fn bench_read_swimmer(mut r: swimmer::Reader<Sensor>) {
    black_box(r.read());
}

#[library_benchmark]
#[bench::run(setup = setup_mutex_read)]
fn bench_read_mutex(m: Mutex<Sensor>) {
    black_box(*m.lock().unwrap());
}

#[library_benchmark]
#[bench::run(setup = setup_rwlock_read)]
fn bench_read_rwlock(rw: RwLock<Sensor>) {
    black_box(*rw.read());
}

// ── Hot write setups (cache lines pre-warmed) ─────────────────────────────────

fn setup_swimmer_write_hot() -> swimmer::Writer<Sensor> {
    let (mut w, _r) = swimmer::new(Sensor::new(0));
    w.write(Sensor::new(1));
    w
}

fn setup_mutex_write_hot() -> Mutex<Sensor> {
    let m = Mutex::new(Sensor::new(0));
    *m.lock().unwrap() = Sensor::new(1);
    m
}

fn setup_rwlock_write_hot() -> RwLock<Sensor> {
    let rw = RwLock::new(Sensor::new(0));
    *rw.write() = Sensor::new(1);
    rw
}

// ── Hot read setups (cache lines pre-warmed) ──────────────────────────────────

fn setup_swimmer_read_hot() -> swimmer::Reader<Sensor> {
    let (mut w, mut r) = swimmer::new(Sensor::new(0));
    w.write(Sensor::new(42));
    let _ = r.read();
    r
}

fn setup_mutex_read_hot() -> Mutex<Sensor> {
    let m = Mutex::new(Sensor::new(42));
    let _ = *m.lock().unwrap();
    m
}

fn setup_rwlock_read_hot() -> RwLock<Sensor> {
    let rw = RwLock::new(Sensor::new(42));
    let _ = *rw.read();
    rw
}

// ── Hot write benchmarks ──────────────────────────────────────────────────────

#[library_benchmark]
#[bench::run(setup = setup_swimmer_write_hot)]
fn bench_write_swimmer_hot(mut w: swimmer::Writer<Sensor>) {
    black_box(w.write(black_box(Sensor::new(1))));
}

#[library_benchmark]
#[bench::run(setup = setup_mutex_write_hot)]
fn bench_write_mutex_hot(m: Mutex<Sensor>) {
    *m.lock().unwrap() = black_box(Sensor::new(1));
}

#[library_benchmark]
#[bench::run(setup = setup_rwlock_write_hot)]
fn bench_write_rwlock_hot(rw: RwLock<Sensor>) {
    *rw.write() = black_box(Sensor::new(1));
}

// ── Hot read benchmarks ───────────────────────────────────────────────────────

#[library_benchmark]
#[bench::run(setup = setup_swimmer_read_hot)]
fn bench_read_swimmer_hot(mut r: swimmer::Reader<Sensor>) {
    black_box(r.read());
}

#[library_benchmark]
#[bench::run(setup = setup_mutex_read_hot)]
fn bench_read_mutex_hot(m: Mutex<Sensor>) {
    black_box(*m.lock().unwrap());
}

#[library_benchmark]
#[bench::run(setup = setup_rwlock_read_hot)]
fn bench_read_rwlock_hot(rw: RwLock<Sensor>) {
    black_box(*rw.read());
}

// ── Groups + entry point ──────────────────────────────────────────────────────

library_benchmark_group!(
    name = write_group;
    benchmarks = bench_write_swimmer, bench_write_mutex, bench_write_rwlock
);

library_benchmark_group!(
    name = read_group;
    benchmarks = bench_read_swimmer, bench_read_mutex, bench_read_rwlock
);

library_benchmark_group!(
    name = write_group_hot;
    benchmarks = bench_write_swimmer_hot, bench_write_mutex_hot, bench_write_rwlock_hot
);

library_benchmark_group!(
    name = read_group_hot;
    benchmarks = bench_read_swimmer_hot, bench_read_mutex_hot, bench_read_rwlock_hot
);

main!(library_benchmark_groups = write_group, read_group, write_group_hot, read_group_hot);
