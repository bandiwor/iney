//! Streaming video decoding pipeline with bounded backpressure queues and A/V clock pacing.
//!
//! Coordinates background video decode producers (`VA-API`, `Vulkan Video`, `dav1d`, or raw NV12
//! sources) with UI presentation without unbounded RAM growth when the UI lags behind decode rate.

use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use iney_render::{RenderBackend, TextureId, YcbcrMatrix};

use crate::color::generate_animated_nv12_frame;
use crate::sync::{AvSyncClock, FrameDecision};
use crate::{DecodedFrame, VideoCodec, VideoPresenter};

/// Bounded buffer configuration for streaming video pipelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoStreamConfig {
    pub codec: VideoCodec,
    /// Maximum decoded frames held in memory before applying backpressure (default: 4 frames).
    pub max_buffered_frames: usize,
    /// If `true`, oldest frame is evicted when full (live low-latency stream);
    /// if `false`, producers block/apply backpressure until space opens (VOD playback).
    pub drop_oldest_on_full: bool,
}

impl Default for VideoStreamConfig {
    fn default() -> Self {
        Self {
            codec: VideoCodec::Av1,
            max_buffered_frames: 4,
            drop_oldest_on_full: false,
        }
    }
}

/// Live streaming pipeline telemetry counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VideoStreamStats {
    pub pushed: u64,
    pub presented: u64,
    pub dropped_late: u64,
    pub dropped_backpressure: u64,
    pub buffered: usize,
}

struct QueueState {
    frames: VecDeque<DecodedFrame>,
    closed: bool,
    stats: VideoStreamStats,
}

/// Thread-safe bounded decoded-frame queue with backpressure & A/V sync pacing.
#[derive(Clone)]
pub struct VideoFrameQueue {
    config: VideoStreamConfig,
    inner: Arc<(Mutex<QueueState>, Condvar)>,
}

impl std::fmt::Debug for VideoFrameQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFrameQueue")
            .field("config", &self.config)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl VideoFrameQueue {
    #[must_use]
    pub fn new(mut config: VideoStreamConfig) -> Self {
        config.max_buffered_frames = config.max_buffered_frames.max(1);
        Self {
            config,
            inner: Arc::new((
                Mutex::new(QueueState {
                    frames: VecDeque::with_capacity(config.max_buffered_frames),
                    closed: false,
                    stats: VideoStreamStats::default(),
                }),
                Condvar::new(),
            )),
        }
    }

    #[must_use]
    pub fn stats(&self) -> VideoStreamStats {
        let mut s = self
            .inner
            .0
            .lock()
            .map_or_else(|_| VideoStreamStats::default(), |g| g.stats);
        if let Ok(g) = self.inner.0.lock() {
            s.buffered = g.frames.len();
        }
        s
    }

    /// Attempts to enqueue a decoded frame without blocking.
    ///
    /// Returns `Ok(true)` if enqueued, `Ok(false)` if full under non-dropping backpressure, or
    /// `Err(BrokenPipe)` if the stream was closed.
    pub fn try_push(&self, frame: DecodedFrame) -> io::Result<bool> {
        let (lock, cv) = &*self.inner;
        let mut guard = lock
            .lock()
            .map_err(|_| io::Error::other("video queue lock poisoned"))?;
        if guard.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "video stream closed",
            ));
        }
        if guard.frames.len() >= self.config.max_buffered_frames {
            if self.config.drop_oldest_on_full {
                let _ = guard.frames.pop_front();
                guard.stats.dropped_backpressure += 1;
            } else {
                return Ok(false);
            }
        }
        guard.frames.push_back(frame);
        guard.stats.pushed += 1;
        guard.stats.buffered = guard.frames.len();
        cv.notify_all();
        Ok(true)
    }

    /// Enqueues `frame`, blocking up to `timeout` while the queue is full (VOD backpressure).
    pub fn push_blocking(&self, frame: DecodedFrame, timeout: Duration) -> io::Result<bool> {
        let (lock, cv) = &*self.inner;
        let mut guard = lock
            .lock()
            .map_err(|_| io::Error::other("video queue lock poisoned"))?;
        let deadline = std::time::Instant::now() + timeout;
        while !guard.closed && guard.frames.len() >= self.config.max_buffered_frames {
            if self.config.drop_oldest_on_full {
                let _ = guard.frames.pop_front();
                guard.stats.dropped_backpressure += 1;
                break;
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            let (next_guard, res) = cv
                .wait_timeout(guard, remaining)
                .map_err(|_| io::Error::other("video queue condvar poisoned"))?;
            guard = next_guard;
            if res.timed_out() && guard.frames.len() >= self.config.max_buffered_frames {
                return Ok(false);
            }
        }
        if guard.closed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "video stream closed",
            ));
        }
        guard.frames.push_back(frame);
        guard.stats.pushed += 1;
        guard.stats.buffered = guard.frames.len();
        cv.notify_all();
        Ok(true)
    }

    /// Selects the next frame ready for presentation at `audio_clock_ns` according to `sync`,
    /// automatically dropping late frames and waking blocked decode producers!
    pub fn pop_for_clock(
        &self,
        sync: &mut AvSyncClock,
        audio_clock_ns: u64,
    ) -> Option<DecodedFrame> {
        let (lock, cv) = &*self.inner;
        let mut guard = lock.lock().ok()?;
        while let Some(front) = guard.frames.front() {
            match sync.evaluate(front.pts_ns(), audio_clock_ns) {
                FrameDecision::PresentNow => {
                    let frame = guard.frames.pop_front()?;
                    guard.stats.presented += 1;
                    guard.stats.buffered = guard.frames.len();
                    cv.notify_all();
                    return Some(frame);
                }
                FrameDecision::DropLate => {
                    let _ = guard.frames.pop_front();
                    guard.stats.dropped_late += 1;
                    guard.stats.buffered = guard.frames.len();
                    cv.notify_all();
                }
                FrameDecision::Wait(_) => break,
            }
        }
        None
    }

    /// Signals EOF/cancellation and unblocks any waiting decode threads immediately.
    pub fn close(&self) {
        let (lock, cv) = &*self.inner;
        if let Ok(mut guard) = lock.lock() {
            guard.closed = true;
            cv.notify_all();
        }
    }
}

/// Abstract streaming video decoder / frame source feeding [`StreamingVideoPlayer`].
pub trait VideoSource: Send {
    fn next_frame(&mut self) -> Option<DecodedFrame>;
}

const UNLIMITED_FRAMES: u64 = u64::MAX;

/// Deterministic animated NV12 procedural frame source (handy for tests & live media demos).
#[derive(Debug, Clone)]
pub struct Nv12GeneratorSource {
    width: u32,
    height: u32,
    fps: u32,
    frame_idx: u64,
    /// `UNLIMITED_FRAMES` (`u64::MAX`) encodes `None` (`32 B` struct vs `40 B`; preserves `Some(0)`).
    total_frames: u64,
}

const _: () = {
    assert!(size_of::<Nv12GeneratorSource>() == 32);
};

impl Nv12GeneratorSource {
    #[must_use]
    pub const fn new(width: u32, height: u32, fps: u32, total_frames: Option<u64>) -> Self {
        let encoded = match total_frames {
            Some(n) if n < UNLIMITED_FRAMES => n,
            Some(_) => UNLIMITED_FRAMES - 1,
            None => UNLIMITED_FRAMES,
        };
        Self {
            width,
            height,
            fps,
            frame_idx: 0,
            total_frames: encoded,
        }
    }
}

impl VideoSource for Nv12GeneratorSource {
    fn next_frame(&mut self) -> Option<DecodedFrame> {
        if self.total_frames != UNLIMITED_FRAMES && self.frame_idx >= self.total_frames {
            return None;
        }
        let fps = u64::from(self.fps.max(1));
        let pts_ns = self.frame_idx.saturating_mul(1_000_000_000) / fps;
        let time_sec = (pts_ns as f32) * 1e-9;
        let (y_plane, uv_plane) = generate_animated_nv12_frame(self.width, self.height, time_sec);
        self.frame_idx += 1;
        Some(DecodedFrame::CpuNv12 {
            width: self.width,
            height: self.height,
            pts_ns,
            matrix: YcbcrMatrix::Bt709,
            y_plane,
            uv_plane,
        })
    }
}

/// Complete pull/push streaming video player bridging a [`VideoFrameQueue`], [`AvSyncClock`],
/// and [`VideoPresenter`] to `iney-render`.
#[derive(Debug)]
pub struct StreamingVideoPlayer {
    queue: VideoFrameQueue,
    sync: AvSyncClock,
    presenter: VideoPresenter,
    last_texture: Option<TextureId>,
}

impl StreamingVideoPlayer {
    #[must_use]
    pub fn new(config: VideoStreamConfig) -> Self {
        Self {
            queue: VideoFrameQueue::new(config),
            sync: AvSyncClock::default(),
            presenter: VideoPresenter::new(),
            last_texture: None,
        }
    }

    #[must_use]
    pub fn queue(&self) -> VideoFrameQueue {
        self.queue.clone()
    }

    #[must_use]
    pub fn stats(&self) -> VideoStreamStats {
        self.queue.stats()
    }

    /// Advances presentation to `audio_clock_ns` and uploads the newly presented frame (if any).
    pub fn tick_present(
        &mut self,
        audio_clock_ns: u64,
        backend: &mut dyn RenderBackend,
    ) -> Option<TextureId> {
        if let Some(frame) = self.queue.pop_for_clock(&mut self.sync, audio_clock_ns)
            && let Some(tex) = self.presenter.upload_cpu_frame(&frame, backend)
        {
            self.last_texture = Some(tex);
        }
        self.last_texture
    }

    #[must_use]
    pub fn rgba_pixels(&self) -> &[u8] {
        self.presenter.rgba_pixels()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_render::CpuRenderer;

    #[test]
    fn video_stream_enforces_backpressure_drops_late_frames_and_presents_on_clock() {
        let mut player = StreamingVideoPlayer::new(VideoStreamConfig {
            codec: VideoCodec::Av1,
            max_buffered_frames: 2,
            drop_oldest_on_full: false,
        });
        let q = player.queue();
        let mut src = Nv12GeneratorSource::new(64, 48, 30, Some(6));

        // Enqueue 2 frames -> fills bounded queue; 3rd try_push applies backpressure (returns Ok(false)).
        assert!(q.try_push(src.next_frame().expect("f0")).expect("push 0"));
        assert!(q.try_push(src.next_frame().expect("f1")).expect("push 1"));
        let f2 = src.next_frame().expect("f2");
        assert!(!q.try_push(f2.clone()).expect("backpressure"));

        // Present at clock=0ms -> consumes f0, freeing a slot for f2!
        let mut cpu = CpuRenderer::new(64, 48, 1.0);
        assert!(player.tick_present(0, &mut cpu).is_some());
        assert!(q.try_push(f2).expect("slot opened"));

        // Jump clock far ahead (250ms) -> f1 (33ms) and f2 (66ms) are dropped as late cleanly!
        let _ = player.tick_present(250_000_000, &mut cpu);
        let st = player.stats();
        assert_eq!(st.presented, 1);
        assert_eq!(st.dropped_late, 2);
        assert_eq!(st.buffered, 0);
    }
}
