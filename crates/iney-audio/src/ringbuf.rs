//! Wait-free, allocation-free single-producer single-consumer (SPSC) audio ring buffer.
//!
//! Designed for real-time audio callbacks (`PipeWire` / WASAPI / `CoreAudio` / `AAudio`) where
//! locking or allocating causes audible dropouts (xruns).

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

#[repr(align(64))]
struct CachePaddedAtomic(AtomicUsize);

struct RingShared {
    buf: Box<[UnsafeCell<f32>]>,
    mask: usize,
    read_idx: CachePaddedAtomic,
    write_idx: CachePaddedAtomic,
}

// SAFETY: SPSC protocol guarantees `RingProducer` only mutates slots in `[write..read+cap)`
// and advances `write_idx` with Release ordering, while `RingConsumer` only reads slots in
// `[read..write)` after Acquire load of `write_idx` and advances `read_idx` with Release ordering.
unsafe impl Sync for RingShared {}
// SAFETY: `RingShared` contains only `f32` samples and atomics.
unsafe impl Send for RingShared {}

/// Producer half of a wait-free SPSC audio sample ring buffer.
pub struct RingProducer {
    shared: Arc<RingShared>,
}

/// Consumer half of a wait-free SPSC audio sample ring buffer.
pub struct RingConsumer {
    shared: Arc<RingShared>,
}

impl std::fmt::Debug for RingProducer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RingProducer")
            .field("capacity", &self.capacity())
            .field("available_write", &self.available_write())
            .finish()
    }
}

impl std::fmt::Debug for RingConsumer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RingConsumer")
            .field("capacity", &self.capacity())
            .field("available_read", &self.available_read())
            .finish()
    }
}

/// Creates a power-of-two capacity wait-free SPSC `f32` ring buffer pair.
pub fn spsc_ring(min_capacity: usize) -> (RingProducer, RingConsumer) {
    let cap = min_capacity.max(16).next_power_of_two();
    let mut vec = Vec::with_capacity(cap);
    for _ in 0..cap {
        vec.push(UnsafeCell::new(0.0_f32));
    }
    let shared = Arc::new(RingShared {
        buf: vec.into_boxed_slice(),
        mask: cap - 1,
        read_idx: CachePaddedAtomic(AtomicUsize::new(0)),
        write_idx: CachePaddedAtomic(AtomicUsize::new(0)),
    });
    (
        RingProducer {
            shared: Arc::clone(&shared),
        },
        RingConsumer { shared },
    )
}

impl RingProducer {
    /// Total sample capacity of the ring buffer.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// Number of sample slots currently free for writing.
    #[inline]
    pub fn available_write(&self) -> usize {
        let w = self.shared.write_idx.0.load(Ordering::Relaxed);
        let r = self.shared.read_idx.0.load(Ordering::Acquire);
        self.capacity().saturating_sub(w.wrapping_sub(r))
    }

    /// Writes as many samples from `src` as fit without blocking; returns count written.
    pub fn write_slice(&mut self, src: &[f32]) -> usize {
        let w = self.shared.write_idx.0.load(Ordering::Relaxed);
        let r = self.shared.read_idx.0.load(Ordering::Acquire);
        let cap = self.capacity();
        let free = cap.saturating_sub(w.wrapping_sub(r));
        let count = src.len().min(free);
        if count == 0 {
            return 0;
        }
        let start = w & self.shared.mask;
        let first = count.min(cap - start);
        let second = count - first;
        // SAFETY: SPSC protocol guarantees `[w..w+count)` maps to disjoint segments
        // `[start..start+first)` and `[0..second)` exclusively writable by the producer,
        // and `UnsafeCell<f32>` is `#[repr(transparent)]` over `f32`.
        unsafe {
            let base = self.shared.buf.as_ptr().cast::<f32>().cast_mut();
            std::ptr::copy_nonoverlapping(src.as_ptr(), base.add(start), first);
            if second > 0 {
                std::ptr::copy_nonoverlapping(src.as_ptr().add(first), base, second);
            }
        }
        self.shared
            .write_idx
            .0
            .store(w.wrapping_add(count), Ordering::Release);
        count
    }
}

impl RingConsumer {
    /// Total sample capacity of the ring buffer.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.shared.mask + 1
    }

    /// Number of samples currently queued for reading.
    #[inline]
    pub fn available_read(&self) -> usize {
        let r = self.shared.read_idx.0.load(Ordering::Relaxed);
        let w = self.shared.write_idx.0.load(Ordering::Acquire);
        w.wrapping_sub(r)
    }

    /// Reads up to `dst.len()` samples without blocking; returns count read.
    pub fn read_slice(&mut self, dst: &mut [f32]) -> usize {
        let r = self.shared.read_idx.0.load(Ordering::Relaxed);
        let w = self.shared.write_idx.0.load(Ordering::Acquire);
        let avail = w.wrapping_sub(r);
        let count = dst.len().min(avail);
        if count == 0 {
            return 0;
        }
        let cap = self.capacity();
        let start = r & self.shared.mask;
        let first = count.min(cap - start);
        let second = count - first;
        // SAFETY: SPSC protocol guarantees `[r..r+count)` maps to disjoint segments
        // `[start..start+first)` and `[0..second)` exclusively readable by the consumer
        // after the Acquire load of `write_idx`, and `UnsafeCell<f32>` is transparent over `f32`.
        unsafe {
            let base = self.shared.buf.as_ptr().cast::<f32>();
            std::ptr::copy_nonoverlapping(base.add(start), dst.as_mut_ptr(), first);
            if second > 0 {
                std::ptr::copy_nonoverlapping(base, dst.as_mut_ptr().add(first), second);
            }
        }
        self.shared
            .read_idx
            .0
            .store(r.wrapping_add(count), Ordering::Release);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spsc_ring_handles_wraparound_and_cross_thread_streaming() {
        let (mut tx, mut rx) = spsc_ring(64);
        assert_eq!(tx.capacity(), 64);

        let total = 20_000_usize;
        let producer = std::thread::spawn(move || {
            let mut sent = 0_usize;
            let mut batch = [0.0_f32; 37];
            while sent < total {
                let n = batch.len().min(total - sent);
                for (i, slot) in batch[..n].iter_mut().enumerate() {
                    *slot = (sent + i) as f32;
                }
                let written = tx.write_slice(&batch[..n]);
                if written == 0 {
                    std::thread::yield_now();
                } else {
                    sent += written;
                }
            }
        });

        let mut received = 0_usize;
        let mut scratch = [0.0_f32; 29];
        while received < total {
            let got = rx.read_slice(&mut scratch);
            if got == 0 {
                std::thread::yield_now();
                continue;
            }
            for &v in &scratch[..got] {
                assert!((v - received as f32).abs() < 1e-3);
                received += 1;
            }
        }
        producer.join().expect("producer join");
        assert_eq!(rx.available_read(), 0);
    }
}
