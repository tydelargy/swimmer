use std::{
    cell::UnsafeCell,
    hint,
    mem::MaybeUninit,
    ptr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering, fence},
    },
};

// ── Cache-line padding ────────────────────────────────────────────────────────

/// Forces `T` onto its own 64-byte cache line, eliminating false sharing between
/// the sequence counter and the data value.
#[repr(align(64))]
struct CachePadded<T>(T);

// ── Shared state ─────────────────────────────────────────────────────────────

/// Seqlock inner state.
///
/// - `seq`  (cache line 0): sequence counter.  Odd while a write is in progress;
///   even when stable.  **Written by the writer via plain `store`**, read by
///   readers via `load`.  Placing it on a dedicated cache line means reader loads
///   do not false-share with the data write on line 1.
///
/// - `data` (cache line 1): the shared value.  Always initialised after `new()`.
///
/// ## Why plain `store` on the writer side
///
/// A `fetch_add` (i.e. `LOCK XADD` on x86) must acquire the cache line in
/// **M-state** before it can execute.  With N readers keeping `seq` in S-state
/// across their L1 caches, every `fetch_add` stalls the writer waiting for N
/// cache-invalidation acknowledgments — O(N) latency per write.
///
/// A plain `store` on x86 TSO goes into the **store buffer immediately** without
/// waiting for S→I transitions.  Invalidation messages are sent asynchronously
/// while the writer is already executing its next instruction.  Because `Writer`
/// holds `&mut self`, it is the *only* thread that ever writes `seq`, so the
/// RMW atomicity of `fetch_add` is not needed — correctness is preserved.
struct Inner<T> {
    seq: CachePadded<AtomicUsize>,
    data: CachePadded<UnsafeCell<MaybeUninit<T>>>,
}

// Safety: the seqlock protocol ensures readers never observe a partially-written
// `T: Copy`.  `T: Send` is required because the value crosses thread boundaries.
unsafe impl<T: Copy + Send> Send for Inner<T> {}
unsafe impl<T: Copy + Send> Sync for Inner<T> {}

impl<T> Drop for Inner<T> {
    fn drop(&mut self) {
        // Safety: `data` is always initialised after `new()`.
        unsafe { (*self.data.0.get()).assume_init_drop() }
    }
}

// ── Public types ──────────────────────────────────────────────────────────────

/// The sole writer. Not `Clone`; only one writer may exist per channel.
pub struct Writer<T> {
    inner: Arc<Inner<T>>,
    /// Writer-local sequence counter.  Starts at 2; increments by 2 on each
    /// write.  `next_seq - 1` is odd (in-progress marker); `next_seq` is even
    /// (stable marker).  Keeping this local means the writer never reads back
    /// the shared `seq` — both updates are pure plain stores.
    next_seq: usize,
}

/// A reader. `Clone`-able; each clone owns an independent cache of the last
/// successfully observed value.
pub struct Reader<T> {
    inner: Arc<Inner<T>>,
    /// Last known-good value. Returned when a write is in progress (`read()`)
    /// or used as the return slot after a verified copy (`read()` / `read_fresh()`).
    cached: T,
}

unsafe impl<T: Copy + Send> Send for Writer<T> {}
unsafe impl<T: Copy + Send> Send for Reader<T> {}

// ── Factory ───────────────────────────────────────────────────────────────────

/// Create a linked `(Writer, Reader)` pair seeded with `initial`.
///
/// The `Reader` can be cloned arbitrarily many times; each clone holds its own
/// cache and can be moved to a separate thread.
pub fn new<T: Copy>(initial: T) -> (Writer<T>, Reader<T>) {
    let inner = Arc::new(Inner {
        seq: CachePadded(AtomicUsize::new(0)),
        data: CachePadded(UnsafeCell::new(MaybeUninit::new(initial))),
    });
    let writer = Writer {
        inner: Arc::clone(&inner),
        next_seq: 2,
    };
    let reader = Reader {
        inner,
        cached: initial,
    };
    (writer, reader)
}

// ── Writer ────────────────────────────────────────────────────────────────────

impl<T: Copy + Send> Writer<T> {
    /// Publish a new value.  Never spins, never blocks, never waits for readers.
    ///
    /// Uses two plain `store`s (instead of `fetch_add` RMWs) so the writer core
    /// does not stall waiting for reader caches to release the `seq` cache line.
    /// Both stores drain from the store buffer asynchronously while the writer
    /// continues executing — O(1) latency regardless of how many readers exist.
    ///
    /// Readers that call `read()` concurrently may observe the previous value;
    /// readers that call `read_fresh()` will spin until the write completes.
    #[inline(always)]
    pub fn write(&mut self, val: T) {
        // Mark write in progress (seq → odd).
        // Release: ensures the data store below is not reordered before this.
        self.inner.seq.0.store(self.next_seq - 1, Ordering::Release);

        // Safety: `Writer` is the only writer (`&mut self`).  `T: Copy` means
        // no drop glue — overwriting with `ptr::write` is correct.
        unsafe { ptr::write((*self.inner.data.0.get()).as_mut_ptr(), val) };

        // Mark write complete (seq → even).
        // Release: ensures the data store above is visible to any reader that
        // Acquire-loads this seq value.
        self.inner.seq.0.store(self.next_seq, Ordering::Release);

        self.next_seq += 2;
    }
}

// ── Reader ────────────────────────────────────────────────────────────────────

impl<T: Copy + Send> Reader<T> {
    /// Return a reference to the best available value.  Never spins or blocks.
    ///
    /// - If a write is in progress the **previous** stable value is returned
    ///   immediately from the local cache.
    /// - If no write is in progress a fresh snapshot is attempted; if a write
    ///   races with the copy the previous stable value is returned instead.
    ///
    /// At most one write behind; no torn reads are possible.
    #[inline(always)]
    pub fn read(&mut self) -> &T {
        let seq = self.inner.seq.0.load(Ordering::Acquire);

        // Fast path: write in progress — return stale cache immediately.
        if seq & 1 == 1 {
            return &self.cached;
        }

        // Compiler barrier: prevents the data read from floating before the
        // seq load above.  (The Acquire on the load already provides this on
        // x86, but the fence makes the intent explicit and is correct on
        // weakly-ordered architectures too.)
        fence(Ordering::Acquire);

        // Safety: `T: Copy`; `assume_init_read` is `ptr::read`.  If a write
        // races we detect it via the post-read seq check and discard the copy.
        let tmp: T = unsafe { (*self.inner.data.0.get()).assume_init_read() };

        // Compiler barrier: prevents the data read from floating *after* the
        // seq check below, which would allow the compiler to observe seq2
        // before the data copy completes.
        fence(Ordering::Acquire);

        // Relaxed is sufficient here: the preceding fence provides the
        // necessary ordering; we only need the raw value to compare.
        if self.inner.seq.0.load(Ordering::Relaxed) == seq {
            // Stable window: seq was even and unchanged across the copy.
            self.cached = tmp;
        }
        // If seq changed a write raced with us; discard `tmp`, keep cache.

        &self.cached
    }

    /// Return a reference to a freshly-read value, spinning until a clean
    /// (uncontended) snapshot can be obtained.
    ///
    /// Prefer `read()` on hot paths where stale data is acceptable.
    #[inline(always)]
    pub fn read_fresh(&mut self) -> &T {
        loop {
            let seq = self.inner.seq.0.load(Ordering::Acquire);

            if seq & 1 == 1 {
                // Write in progress: pace the spin to reduce bus traffic.
                // Without this backoff the tight inlined loop hammers the seq
                // cache line across all reader cores simultaneously.
                for _ in 0..8 {
                    hint::spin_loop();
                }
                continue;
            }

            fence(Ordering::Acquire);
            // Safety: same as `read()`.
            let tmp: T = unsafe { (*self.inner.data.0.get()).assume_init_read() };
            fence(Ordering::Acquire);

            if self.inner.seq.0.load(Ordering::Relaxed) == seq {
                self.cached = tmp;
                return &self.cached;
            }

            // Seq changed mid-copy: a write raced us.  Back off before retry.
            for _ in 0..8 {
                hint::spin_loop();
            }
        }
    }
}

impl<T: Copy> Clone for Reader<T> {
    fn clone(&self) -> Self {
        Reader {
            inner: Arc::clone(&self.inner),
            cached: self.cached,
        }
    }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn initial_value_readable() {
        let (_w, mut r) = new(0u32);
        assert_eq!(*r.read(), 0);
    }

    #[test]
    fn basic_write_read() {
        let (mut w, mut r) = new(0u32);
        w.write(42);
        assert_eq!(*r.read_fresh(), 42);
    }

    #[test]
    fn multiple_writes() {
        let (mut w, mut r) = new(0u32);
        for i in 0..100 {
            w.write(i);
        }
        assert_eq!(*r.read_fresh(), 99);
    }

    #[test]
    fn reader_clone_sees_same_value() {
        let (mut w, mut r1) = new(0u32);
        let mut r2 = r1.clone();
        w.write(99);
        assert_eq!(*r1.read_fresh(), 99);
        assert_eq!(*r2.read_fresh(), 99);
    }

    #[test]
    fn multithreaded_readers() {
        let (mut w, r) = new(0u64);
        w.write(777);

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let mut rc = r.clone();
                thread::spawn(move || {
                    assert_eq!(*rc.read_fresh(), 777);
                })
            })
            .collect();

        for h in handles {
            h.join().unwrap();
        }
    }

    #[test]
    fn concurrent_writer_and_readers() {
        let (mut w, r) = new(0u64);

        let reader_handles: Vec<_> = (0..4)
            .map(|_| {
                let mut rc = r.clone();
                thread::spawn(move || {
                    for _ in 0..5_000 {
                        let v = *rc.read();
                        assert!(v <= 10_000, "saw impossible value {v}");
                    }
                })
            })
            .collect();

        let writer_handle = thread::spawn(move || {
            for i in 1u64..=10_000 {
                w.write(i);
            }
        });

        writer_handle.join().unwrap();
        for h in reader_handles {
            h.join().unwrap();
        }
    }

    #[test]
    fn works_with_copy_struct() {
        #[derive(Copy, Clone, PartialEq, Debug)]
        struct Sensor {
            x: f32,
            y: f32,
            z: f32,
        }

        let init = Sensor {
            x: 0.0,
            y: 0.0,
            z: 0.0,
        };
        let (mut w, mut r) = new(init);

        w.write(Sensor {
            x: 1.0,
            y: 2.0,
            z: 3.0,
        });
        let v = *r.read_fresh();
        assert_eq!(
            v,
            Sensor {
                x: 1.0,
                y: 2.0,
                z: 3.0
            }
        );
    }

    #[test]
    fn no_torn_reads_under_contention() {
        // Each write produces a Sensor where all three fields are equal.
        // `read()` either returns the previous stable cache or a freshly
        // verified snapshot — a partially-written value is never observable.
        #[derive(Copy, Clone, Debug)]
        struct Sensor {
            x: u64,
            y: u64,
            z: u64,
        }

        let (mut w, r) = new(Sensor { x: 0, y: 0, z: 0 });

        let reader_handles: Vec<_> = (0..4)
            .map(|_| {
                let mut rc = r.clone();
                thread::spawn(move || {
                    for _ in 0..10_000 {
                        let v = *rc.read();
                        assert_eq!(v.x, v.y, "torn read: x={} y={} z={}", v.x, v.y, v.z);
                        assert_eq!(v.y, v.z, "torn read: x={} y={} z={}", v.x, v.y, v.z);
                    }
                })
            })
            .collect();

        let writer_handle = thread::spawn(move || {
            for i in 1u64..=10_000 {
                w.write(Sensor { x: i, y: i, z: i });
            }
        });

        writer_handle.join().unwrap();
        for h in reader_handles {
            h.join().unwrap();
        }
    }
}
