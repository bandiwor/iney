//! Bounded backpressure streaming audio queue coordinating background decoders
//! (`AudioDecoderStream`) with real-time playback sinks without unbounded RAM growth.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::AudioSpec;

/// Capacity and watermark thresholds for [`AudioStreamBuffer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioStreamConfig {
    pub spec: AudioSpec,
    /// Maximum interleaved `f32` samples buffered before applying producer backpressure.
    pub max_buffered_samples: usize,
    /// Low-watermark sample count triggering decoder refill notifications.
    pub low_watermark_samples: usize,
}

impl Default for AudioStreamConfig {
    fn default() -> Self {
        let spec = AudioSpec::default();
        // Default 500 ms buffer cap, 150 ms low watermark.
        let half_sec = (spec.sample_rate as usize * usize::from(spec.channels)) / 2;
        Self {
            spec,
            max_buffered_samples: half_sec.max(4096),
            low_watermark_samples: (half_sec / 3).max(1024),
        }
    }
}

/// Live telemetry counters for a bounded streaming audio queue.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AudioStreamStats {
    pub pushed_samples: u64,
    pub consumed_samples: u64,
    pub underruns: u64,
    pub buffered_samples: usize,
}

struct AudioQueueState {
    samples: VecDeque<f32>,
    closed: bool,
    stats: AudioStreamStats,
}

/// Thread-safe bounded PCM `f32` stream queue with cooperative backpressure & low-watermark waking.
#[derive(Clone)]
pub struct AudioStreamBuffer {
    config: AudioStreamConfig,
    inner: Arc<(Mutex<AudioQueueState>, Condvar)>,
}

impl std::fmt::Debug for AudioStreamBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioStreamBuffer")
            .field("config", &self.config)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl AudioStreamBuffer {
    #[must_use]
    pub fn new(mut config: AudioStreamConfig) -> Self {
        config.max_buffered_samples = config.max_buffered_samples.max(256);
        config.low_watermark_samples = config
            .low_watermark_samples
            .min(config.max_buffered_samples);
        Self {
            config,
            inner: Arc::new((
                Mutex::new(AudioQueueState {
                    samples: VecDeque::with_capacity(config.max_buffered_samples),
                    closed: false,
                    stats: AudioStreamStats::default(),
                }),
                Condvar::new(),
            )),
        }
    }

    #[must_use]
    pub fn stats(&self) -> AudioStreamStats {
        self.inner
            .0
            .lock()
            .map_or_else(|_| AudioStreamStats::default(), |g| g.stats)
    }

    /// Returns `true` when buffered samples have dropped below the configured low watermark.
    #[must_use]
    pub fn needs_refill(&self) -> bool {
        self.inner
            .0
            .lock()
            .is_ok_and(|g| !g.closed && g.samples.len() <= self.config.low_watermark_samples)
    }

    /// Non-blocking write of as many samples as fit under the backpressure cap.
    pub fn try_push(&self, src: &[f32]) -> io::Result<usize> {
        let (lock, cv) = &*self.inner;
        let mut guard = lock
            .lock()
            .map_err(|_| io::Error::other("audio stream lock poisoned"))?;
        if guard.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "audio stream closed",
            ));
        }
        let free = self
            .config
            .max_buffered_samples
            .saturating_sub(guard.samples.len());
        let count = src.len().min(free);
        if count > 0 {
            guard.samples.extend(&src[..count]);
            guard.stats.pushed_samples += count as u64;
            guard.stats.buffered_samples = guard.samples.len();
            cv.notify_all();
        }
        Ok(count)
    }

    /// Blocking backpressure push writing all of `src` (or returning early on `timeout` / close).
    pub fn push_blocking(&self, src: &[f32], timeout: Duration) -> io::Result<usize> {
        let (lock, cv) = &*self.inner;
        let mut guard = lock
            .lock()
            .map_err(|_| io::Error::other("audio stream lock poisoned"))?;
        let deadline = Instant::now() + timeout;
        let mut written = 0;

        while written < src.len() {
            if guard.closed {
                return Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "audio stream closed",
                ));
            }
            let free = self
                .config
                .max_buffered_samples
                .saturating_sub(guard.samples.len());
            if free > 0 {
                let take = (src.len() - written).min(free);
                guard.samples.extend(&src[written..written + take]);
                written += take;
                guard.stats.pushed_samples += take as u64;
                guard.stats.buffered_samples = guard.samples.len();
                cv.notify_all();
                continue;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            let (next_guard, res) = cv
                .wait_timeout(guard, remaining)
                .map_err(|_| io::Error::other("audio stream condvar poisoned"))?;
            guard = next_guard;
            if res.timed_out() && guard.samples.len() >= self.config.max_buffered_samples {
                break;
            }
        }
        Ok(written)
    }

    /// Consumes up to `dst.len()` samples, waking blocked decoder producers once space opens.
    pub fn pop_into(&self, dst: &mut [f32]) -> usize {
        let (lock, cv) = &*self.inner;
        let Ok(mut guard) = lock.lock() else {
            return 0;
        };
        let count = dst.len().min(guard.samples.len());
        if count > 0 {
            let (front, back) = guard.samples.as_slices();
            let first = count.min(front.len());
            dst[..first].copy_from_slice(&front[..first]);
            let second = count - first;
            if second > 0 {
                dst[first..count].copy_from_slice(&back[..second]);
            }
            guard.samples.drain(..count);
        }
        if count < dst.len() {
            guard.stats.underruns += 1;
        }
        guard.stats.consumed_samples += count as u64;
        guard.stats.buffered_samples = guard.samples.len();
        if count > 0 {
            cv.notify_all();
        }
        count
    }

    /// Signals EOF/cancellation and wakes all blocked decoder producers immediately.
    pub fn close(&self) {
        let (lock, cv) = &*self.inner;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cv.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_stream_buffer_enforces_backpressure_watermarks_and_clean_close() {
        let buf = AudioStreamBuffer::new(AudioStreamConfig {
            spec: AudioSpec::default(),
            max_buffered_samples: 512,
            low_watermark_samples: 256,
        });
        assert!(buf.needs_refill());

        let chunk = [0.5_f32; 300];
        assert_eq!(buf.try_push(&chunk).expect("push 1"), 300);
        assert!(!buf.needs_refill());
        // Second push caps strictly at remaining 212 samples (backpressure!).
        assert_eq!(buf.try_push(&chunk).expect("push 2"), 212);
        assert_eq!(buf.try_push(&chunk).expect("full"), 0);

        let mut out = [0.0_f32; 400];
        assert_eq!(buf.pop_into(&mut out), 400);
        assert!(buf.needs_refill());
        assert_eq!(buf.stats().buffered_samples, 112);

        buf.close();
        assert!(buf.try_push(&[0.0; 8]).is_err());
    }
}
