//! Payload size scaling benchmarks — swimmer only.
//!
//! Measures write / read / write-under-4-readers latency as the value type grows
//! from 8 B (one `u64`) to 256 B (four cache lines). Shows where memcpy cost
//! overtakes atomic overhead and how copy cost interacts with reader pressure.
//!
//! # Groups
//!
//! `payload_8B`, `payload_16B`, `payload_32B`, `payload_64B`, `payload_128B`, `payload_256B`
//!
//! # Run
//!
//! ```bash
//! cargo bench --bench payload
//! cargo bench --bench payload -- payload_64     # single size
//! ```

use std::{
    hint::black_box,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Instant,
};

use criterion::{Criterion, criterion_group, criterion_main};

fn payload_size_bench<const N: usize>(c: &mut Criterion) {
    let bytes = N * 8;
    let mut group = c.benchmark_group(format!("payload_{bytes}B"));

    group.bench_function("write", |b| {
        let (mut w, _r) = swimmer::new([0u64; N]);
        let mut i = 0u64;
        b.iter(|| {
            let mut payload = [i; N];
            payload[N - 1] = i;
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
            for h in readers {
                h.join().unwrap();
            }
            elapsed
        });
    });

    group.finish();
}

fn payload_8b(c: &mut Criterion) {
    payload_size_bench::<1>(c);
}
fn payload_16b(c: &mut Criterion) {
    payload_size_bench::<2>(c);
}
fn payload_32b(c: &mut Criterion) {
    payload_size_bench::<4>(c);
}
fn payload_64b(c: &mut Criterion) {
    payload_size_bench::<8>(c);
}
fn payload_128b(c: &mut Criterion) {
    payload_size_bench::<16>(c);
}
fn payload_256b(c: &mut Criterion) {
    payload_size_bench::<32>(c);
}

criterion_group!(benches, payload_8b, payload_16b, payload_32b, payload_64b, payload_128b, payload_256b);
criterion_main!(benches);
