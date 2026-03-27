//! Payload size scaling benchmarks — instruction counts via iai-callgrind.
//!
//! Measures write and read cost as the value type grows from 8 B to 256 B,
//! showing where memcpy cost overtakes atomic overhead.
//!
//! # Groups
//!
//! `payload_8b`, `payload_16b`, `payload_32b`, `payload_64b`, `payload_128b`, `payload_256b`
//!
//! Each group contains:
//! - `bench_write` — `write()` with an N-element `[u64; N]` payload
//! - `bench_read`  — `read()` with no concurrent writer
//!
//! # Run
//!
//! ```bash
//! cargo bench --bench payload
//! cargo bench --bench payload -- payload_64b   # single size
//! ```
//!
//! Requires `valgrind >= 3.20` and `cargo install iai-callgrind-runner`.

use iai_callgrind::{library_benchmark, library_benchmark_group, main};
use std::hint::black_box;

// ── 8 B — [u64; 1] ───────────────────────────────────────────────────────────

fn setup_write_8b() -> (swimmer::Writer<[u64; 1]>, [u64; 1]) {
    (swimmer::new([0u64; 1]).0, [1u64; 1])
}
fn setup_read_8b() -> swimmer::Reader<[u64; 1]> {
    let (mut w, r) = swimmer::new([0u64; 1]);
    w.write([42u64; 1]);
    r
}

#[library_benchmark]
#[bench::run(setup = setup_write_8b)]
fn bench_write_8b(state: (swimmer::Writer<[u64; 1]>, [u64; 1])) {
    let (mut w, payload) = state;
    black_box(w.write(black_box(payload)));
}

#[library_benchmark]
#[bench::run(setup = setup_read_8b)]
fn bench_read_8b(mut r: swimmer::Reader<[u64; 1]>) {
    black_box(r.read());
}

library_benchmark_group!(name = payload_8b; benchmarks = bench_write_8b, bench_read_8b);

// ── 16 B — [u64; 2] ──────────────────────────────────────────────────────────

fn setup_write_16b() -> (swimmer::Writer<[u64; 2]>, [u64; 2]) {
    (swimmer::new([0u64; 2]).0, [1u64; 2])
}
fn setup_read_16b() -> swimmer::Reader<[u64; 2]> {
    let (mut w, r) = swimmer::new([0u64; 2]);
    w.write([42u64; 2]);
    r
}

#[library_benchmark]
#[bench::run(setup = setup_write_16b)]
fn bench_write_16b(state: (swimmer::Writer<[u64; 2]>, [u64; 2])) {
    let (mut w, payload) = state;
    black_box(w.write(black_box(payload)));
}

#[library_benchmark]
#[bench::run(setup = setup_read_16b)]
fn bench_read_16b(mut r: swimmer::Reader<[u64; 2]>) {
    black_box(r.read());
}

library_benchmark_group!(name = payload_16b; benchmarks = bench_write_16b, bench_read_16b);

// ── 32 B — [u64; 4] ──────────────────────────────────────────────────────────

fn setup_write_32b() -> (swimmer::Writer<[u64; 4]>, [u64; 4]) {
    (swimmer::new([0u64; 4]).0, [1u64; 4])
}
fn setup_read_32b() -> swimmer::Reader<[u64; 4]> {
    let (mut w, r) = swimmer::new([0u64; 4]);
    w.write([42u64; 4]);
    r
}

#[library_benchmark]
#[bench::run(setup = setup_write_32b)]
fn bench_write_32b(state: (swimmer::Writer<[u64; 4]>, [u64; 4])) {
    let (mut w, payload) = state;
    black_box(w.write(black_box(payload)));
}

#[library_benchmark]
#[bench::run(setup = setup_read_32b)]
fn bench_read_32b(mut r: swimmer::Reader<[u64; 4]>) {
    black_box(r.read());
}

library_benchmark_group!(name = payload_32b; benchmarks = bench_write_32b, bench_read_32b);

// ── 64 B — [u64; 8] ──────────────────────────────────────────────────────────

fn setup_write_64b() -> (swimmer::Writer<[u64; 8]>, [u64; 8]) {
    (swimmer::new([0u64; 8]).0, [1u64; 8])
}
fn setup_read_64b() -> swimmer::Reader<[u64; 8]> {
    let (mut w, r) = swimmer::new([0u64; 8]);
    w.write([42u64; 8]);
    r
}

#[library_benchmark]
#[bench::run(setup = setup_write_64b)]
fn bench_write_64b(state: (swimmer::Writer<[u64; 8]>, [u64; 8])) {
    let (mut w, payload) = state;
    black_box(w.write(black_box(payload)));
}

#[library_benchmark]
#[bench::run(setup = setup_read_64b)]
fn bench_read_64b(mut r: swimmer::Reader<[u64; 8]>) {
    black_box(r.read());
}

library_benchmark_group!(name = payload_64b; benchmarks = bench_write_64b, bench_read_64b);

// ── 128 B — [u64; 16] ────────────────────────────────────────────────────────

fn setup_write_128b() -> (swimmer::Writer<[u64; 16]>, [u64; 16]) {
    (swimmer::new([0u64; 16]).0, [1u64; 16])
}
fn setup_read_128b() -> swimmer::Reader<[u64; 16]> {
    let (mut w, r) = swimmer::new([0u64; 16]);
    w.write([42u64; 16]);
    r
}

#[library_benchmark]
#[bench::run(setup = setup_write_128b)]
fn bench_write_128b(state: (swimmer::Writer<[u64; 16]>, [u64; 16])) {
    let (mut w, payload) = state;
    black_box(w.write(black_box(payload)));
}

#[library_benchmark]
#[bench::run(setup = setup_read_128b)]
fn bench_read_128b(mut r: swimmer::Reader<[u64; 16]>) {
    black_box(r.read());
}

library_benchmark_group!(name = payload_128b; benchmarks = bench_write_128b, bench_read_128b);

// ── 256 B — [u64; 32] ────────────────────────────────────────────────────────

fn setup_write_256b() -> (swimmer::Writer<[u64; 32]>, [u64; 32]) {
    (swimmer::new([0u64; 32]).0, [1u64; 32])
}
fn setup_read_256b() -> swimmer::Reader<[u64; 32]> {
    let (mut w, r) = swimmer::new([0u64; 32]);
    w.write([42u64; 32]);
    r
}

#[library_benchmark]
#[bench::run(setup = setup_write_256b)]
fn bench_write_256b(state: (swimmer::Writer<[u64; 32]>, [u64; 32])) {
    let (mut w, payload) = state;
    black_box(w.write(black_box(payload)));
}

#[library_benchmark]
#[bench::run(setup = setup_read_256b)]
fn bench_read_256b(mut r: swimmer::Reader<[u64; 32]>) {
    black_box(r.read());
}

library_benchmark_group!(name = payload_256b; benchmarks = bench_write_256b, bench_read_256b);

// ── Entry point ───────────────────────────────────────────────────────────────

main!(
    library_benchmark_groups =
        payload_8b,
        payload_16b,
        payload_32b,
        payload_64b,
        payload_128b,
        payload_256b
);
