//! Audio-master A/V clock synchronization with jitter tolerance and late-frame dropping.

use std::time::{Duration, Instant};

use iney_audio::AudioBackend;

/// Scheduling decision for the next decoded video frame relative to the master audio clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDecision {
    /// Present this frame immediately on the next compositor vblank.
    PresentNow,
    /// Frame is early; wait this duration before presenting.
    Wait(Duration),
    /// Frame is significantly behind audio (`> drop_threshold_ns`); drop to regain sync.
    DropLate,
}

/// Master A/V synchronizer locked to `iney_audio::AudioBackend::playback_clock_ns()`
/// (or monotonic wall time when audio is muted/unavailable).
#[derive(Debug, Clone)]
pub struct AvSyncClock {
    start_instant: Instant,
    base_offset_ns: i64,
    early_tolerance_ns: i64,
    drop_threshold_ns: i64,
    presented_frames: u64,
    dropped_frames: u64,
}

impl Default for AvSyncClock {
    fn default() -> Self {
        Self::new()
    }
}

impl AvSyncClock {
    pub fn new() -> Self {
        Self {
            start_instant: Instant::now(),
            base_offset_ns: 0,
            early_tolerance_ns: 8_000_000, // 8 ms window -> present on current vblank
            drop_threshold_ns: 45_000_000, // > 45 ms late -> drop frame
            presented_frames: 0,
            dropped_frames: 0,
        }
    }

    /// Resets playback timeline origin (e.g. on seek or restart).
    pub fn reset(&mut self, offset_ns: i64) {
        self.start_instant = Instant::now();
        self.base_offset_ns = offset_ns;
    }

    /// Reads current master clock in nanoseconds from `audio` (falling back to monotonic clock
    /// if the audio device has not started advancing frames yet).
    pub fn master_clock_ns(&self, audio: Option<&dyn AudioBackend>) -> u64 {
        if let Some(a) = audio {
            let clk = a.playback_clock_ns();
            if clk > 0 {
                return (clk as i64 + self.base_offset_ns).max(0) as u64;
            }
        }
        let wall = self
            .start_instant
            .elapsed()
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        (wall + self.base_offset_ns).max(0) as u64
    }

    /// Evaluates whether a frame at `pts_ns` should be presented now, delayed, or dropped.
    pub fn evaluate(&mut self, pts_ns: u64, master_ns: u64) -> FrameDecision {
        let delta = (pts_ns as i64) - (master_ns as i64);
        if delta > self.early_tolerance_ns {
            FrameDecision::Wait(Duration::from_nanos(delta as u64))
        } else if delta < -self.drop_threshold_ns {
            self.dropped_frames += 1;
            FrameDecision::DropLate
        } else {
            self.presented_frames += 1;
            FrameDecision::PresentNow
        }
    }

    pub const fn presented_frames(&self) -> u64 {
        self.presented_frames
    }

    pub const fn dropped_frames(&self) -> u64 {
        self.dropped_frames
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn av_sync_decides_wait_present_and_drop_accurately() {
        let mut sync = AvSyncClock::new();
        assert_eq!(
            sync.evaluate(100_000_000, 96_000_000),
            FrameDecision::PresentNow
        );
        assert!(matches!(
            sync.evaluate(130_000_000, 100_000_000),
            FrameDecision::Wait(d) if d.as_millis() == 30
        ));
        assert_eq!(
            sync.evaluate(40_000_000, 100_000_000),
            FrameDecision::DropLate
        );
        assert_eq!(sync.presented_frames(), 1);
        assert_eq!(sync.dropped_frames(), 1);
    }
}
