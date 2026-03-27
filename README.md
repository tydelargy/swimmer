# swimmer

## Just Keep Swimming

A **Single-Writer Multi-Reader** (SWMR) channel built for speed, not strict consistency.

Designed for high-rate single-producer workloads — sensor pipelines, game state, telemetry — where
you have one authoritative source writing continuously and many consumers reading as fast as they
like. The writer **never blocks, never spins, and never waits for readers**. Readers can choose
between an instant non-blocking read (possibly one value stale) and a spinning fresh read that
guarantees a consistent snapshot.

## When to use it

- You have **exactly one writer** and **any number of readers**.
- Your data type is `Copy` (scalars, small structs, sensor readings, game state snapshots).
- Missing one update on a reader is **acceptable** — e.g. reading a sensor value a few
  microseconds out of date does not matter.
- You want the writer to be completely independent of reader activity: its publish latency must
  not grow as you add more readers.

If you need strong sequential consistency, use `std::sync::RwLock` or `parking_lot::RwLock`.

## Quick start

```rust
use swimmer;

#[derive(Copy, Clone)]
struct Imu { ax: f32, ay: f32, az: f32, timestamp_us: u32 }

let initial = Imu { ax: 0.0, ay: 0.0, az: 0.0, timestamp_us: 0 };
let (mut writer, reader) = swimmer::new(initial);

// Writer thread — runs on its own core, publishes at sensor rate
std::thread::spawn(move || {
    loop {
        let sample = read_from_hardware();
        writer.write(sample);      // never blocks, never waits
    }
});

// Spawn as many reader threads as you need
for _ in 0..4 {
    let mut r = reader.clone();
    std::thread::spawn(move || {
        loop {
            let val = r.read();          // non-blocking, possibly one sample stale
            process(val);

            // or, when you need a guaranteed fresh snapshot:
            let val = r.read_fresh();    // spins until a clean read
        }
    });
}
```

## API

### `swimmer::new(initial: T) -> (Writer<T>, Reader<T>)`

Creates a channel seeded with `initial`. The `Reader` can be cloned any number of times; each
clone holds its own cached value and can be sent to a separate thread.

Requires `T: Copy`.

### `Writer::write(&mut self, val: T)`

Publishes a new value.

- **Never blocks. Never spins. Never waits for readers.**
- O(1) latency regardless of how many `Reader` clones exist.
- The writer holds `&mut self` — the single-writer invariant is enforced by the Rust type system.

### `Reader::read(&mut self) -> &T`

Returns the best available value without ever blocking or spinning.

- If a write is currently in progress, returns the **previous stable value** from the local cache.
- If no write is in progress, attempts a fresh snapshot; returns the cached value if a write races
  with the copy.
- **At most one write behind. No torn reads.**

### `Reader::read_fresh(&mut self) -> &T`

Spins until a clean snapshot (even sequence, unchanged across the data copy) can be obtained.
Use on paths where stale data is not acceptable and bounded spin time is fine.

### `Reader::clone(&self) -> Reader<T>`

Creates an independent reader sharing the same channel. Each clone has its own local cache.
Free to call; clones can be sent to other threads.

## Design

Swimmer is a **seqlock** with three targeted optimisations for the single-writer constraint.

### 1. Cache-line isolation

`Inner<T>` places the sequence counter (`seq`) and the data value (`data`) on separate 64-byte
cache lines.

```
cache line 0: seq   (AtomicUsize — 8 bytes, 56 bytes padding)
cache line 1: data  (UnsafeCell<MaybeUninit<T>>)
```

Without this, every `ptr::write` to `data` would dirty the cache line holding `seq` in all reader
caches, forcing a cross-core fetch on every sequence check.

### 2. Plain stores instead of read-modify-write on the writer

A conventional seqlock uses `fetch_add` (i.e. `LOCK XADD` on x86) to toggle the sequence
counter. `LOCK XADD` is an RMW: it must acquire the cache line in **M (Exclusive) state** before
it can execute. With N readers continuously loading `seq` (keeping it in **S (Shared) state**
across N L1 caches), every `fetch_add` stalls the writer waiting for N cache-invalidation
acknowledgements — O(N) latency per write.

Swimmer uses plain `store` instead. On x86 TSO, a plain store goes into the **store buffer
immediately** without waiting for S→I transitions. Invalidation messages are sent asynchronously
while the writer is already executing its next instruction. Both stores drain together.

This is safe because `Writer` holds `&mut self` — it is the **only thread that ever writes `seq`**,
so the RMW atomicity of `fetch_add` is not needed.

### 3. Writer-local sequence counter

The writer maintains `next_seq: usize` locally (not atomic, not shared). Each write issues
`store(next_seq - 1)` (odd = in-progress) then `store(next_seq)` (even = stable) without reading
back the shared counter. Keeping the counter local means the writer's store-buffer pipeline is
never stalled by its own loads.

### Protocol

**Write cycle (`write()`):**

```
store(seq, next_seq - 1, Release)   // signal: write in progress (odd)
ptr::write(&data, val)              // copy value to shared memory
store(seq, next_seq,     Release)   // signal: write complete (even)
next_seq += 2
```

**Read cycle — `read()` (non-blocking):**

```
seq1 = load(seq, Acquire)           // observe current sequence
if seq1 & 1 == 1: return cached     // odd → write in progress, return stale immediately
fence(Acquire)
tmp  = ptr::read(&data)             // copy value from shared memory
fence(Acquire)
seq2 = load(seq, Relaxed)           // re-observe (fence above provides ordering)
if seq1 == seq2: cached = tmp       // stable window → update local cache
return &cached                      // always consistent: prev stable or fresh snapshot
```

**Read cycle — `read_fresh()` (spinning):**
Same as `read()` but loops with `spin_loop()` hint until the stable-window check passes.

### Memory ordering rationale

| Operation                 | Ordering | Reason                                                                        |
| ------------------------- | -------- | ----------------------------------------------------------------------------- |
| `store(seq, odd)`         | Release  | Prevents the data write from floating before the in-progress signal           |
| `store(seq, even)`        | Release  | Ensures the data write is visible to any reader that Acquire-loads this value |
| `load(seq)` — reader seq1 | Acquire  | Prevents the data read from floating before the seq check                     |
| `fence` after data read   | Acquire  | Compiler barrier: prevents the data read from floating after the seq2 load    |
| `load(seq)` — reader seq2 | Relaxed  | Ordering provided by the preceding fence; raw value comparison only           |

### Operations per cycle

| Path                           | Atomic ops                     | RMW ops | Spins       |
| ------------------------------ | ------------------------------ | ------- | ----------- |
| `write()`                      | 2 × `store` (Release)          | **0**   | **0**       |
| `read()` — write in progress   | 1 × `load` (Acquire)           | 0       | 0           |
| `read()` — stable window       | 2 × `load` (Acquire + Relaxed) | 0       | 0           |
| `read()` — race, return stale  | 2 × `load` (Acquire + Relaxed) | 0       | 0           |
| `read_fresh()` — no contention | 3 × `load`                     | 0       | 0           |
| `read_fresh()` — write raced   | 2–3 × `load` per attempt       | 0       | 1 per retry |

No path ever issues a `LOCK`-prefixed instruction (`fetch_add`, `compare_exchange`, etc.).

### Memory layout

```
Writer {
    inner:    Arc<Inner<T>>,   // shared with all readers via reference count
    next_seq: usize,           // writer-local, never shared, never atomic
}

Reader {
    inner:  Arc<Inner<T>>,
    cached: T,                 // per-reader local value cache
}

Inner<T> {                     // heap-allocated, Arc-shared
    seq:  [u8; 64],            // cache line 0: AtomicUsize + 56 bytes padding
    data: [u8; ≥64],           // cache line 1+: the value
}
```

## Running benchmarks

Two frameworks are used, each for what it measures best:

| File | Framework | Run |
| ---- | --------- | --- |
| `benches/baseline.rs` | iai-callgrind (instruction counts + cache metrics) | `cargo bench --bench baseline` |
| `benches/payload.rs` | iai-callgrind (payload size scaling) | `cargo bench --bench payload` |
| `benches/contention.rs` | Criterion (wall-clock; concurrent/contention) | `cargo bench --bench contention` |

**iai-callgrind setup (one-time):**
```bash
# Requires valgrind >= 3.20
cargo install iai-callgrind-runner
```

## Benchmark results

Measured with `T = Sensor { x: f32, y: f32, z: f32, seq: u32 }` (16 bytes).
All times are **nanoseconds per operation** (lower is better).

### Single-threaded baseline (no concurrent activity)

|               | swimmer    | `std::sync::Mutex` | `parking_lot::RwLock` |
| ------------- | ---------- | ------------------ | --------------------- |
| Write latency | **8.7 ns** | 9.9 ns             | 8.7 ns                |
| Read latency  | **835 ps** | 3.6 ns             | 4.5 ns                |

Swimmer's single-threaded read is ~4× faster than `Mutex` and ~5× faster than `RwLock` because
`read()` issues no OS calls and no lock acquisition — just two loads and a copy.

### Writer throughput under N concurrent spinning readers

These numbers reflect the prototype implementation using `fetch_add` (RMW) for the sequence
counter. The current plain-store implementation eliminates the O(N) cache-invalidation stall;
writer latency is expected to be flat with respect to reader count.

| Readers | swimmer (RMW prototype) | `std::sync::Mutex` | `parking_lot::RwLock` |
| ------- | ----------------------- | ------------------ | --------------------- |
| 1       | 62 ns                   | 55 ns              | **11 ns**             |
| 2       | 97 ns                   | 96 ns              | **15 ns**             |
| 4       | 157 ns                  | 212 ns             | **27 ns**             |
| 8       | 294 ns                  | 574 ns             | **101 ns**            |

`parking_lot::RwLock` wins the writer column because its write-preferring design **parks
(sleeps) readers** when a write is pending — sleeping threads issue no cache traffic. The cost
of that strategy appears in the reader column below.

### Reader throughput under 1 concurrent spinning writer

|         | swimmer `read()` | swimmer `read_fresh()` | `std::sync::Mutex` | `parking_lot::RwLock` |
| ------- | ---------------- | ---------------------- | ------------------ | --------------------- |
| Latency | **1.7 ns**       | 99 ns                  | 35 ns              | 242 ns                |

`read()` is ~20× faster than `Mutex` and ~140× faster than `RwLock` under writer pressure.
`parking_lot::RwLock` readers pay 242 ns because they must be parked and woken by the OS for
every write — the mechanism that makes the writer fast makes the reader slow.

## Constraints and trade-offs

| Constraint                       | Reason                                                                                            |
| -------------------------------- | ------------------------------------------------------------------------------------------------- |
| `T: Copy`                        | Values are copied across thread boundaries without allocation or drop glue                        |
| Single writer                    | `&mut self` on `write()` — enforced at compile time, zero runtime cost                            |
| `read()` may be one write behind | The writer never waits, so readers may observe the previous value during an in-flight write       |
| `read_fresh()` spins             | No OS-assisted waiting; suitable for short critical paths, not long-running waits                 |
| No `Sync` on `Writer`            | Writers must not be shared across threads; drive the writer from a single thread or via a channel |

## Licence

MIT OR Apache-2.0
