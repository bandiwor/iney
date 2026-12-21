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

const AUDIO_ORIGIN_UNSET: i64 = i64::MIN;

/// Master A/V synchronizer locked to `iney_audio::AudioBackend::playback_clock_ns()`
/// (or monotonic wall time when audio is muted/unavailable), with smooth inter-quantum
/// interpolation (eliminating staircase stuttering on 21ms–85ms `PipeWire` / Bluetooth audio
/// buffers) and clean [`Self::rebase`] for pause/resume/seek.
#[derive(Debug, Clone)]
pub struct AvSyncClock {
    start_instant: Instant,
    base_offset_ns: i64,
    /// `AUDIO_ORIGIN_UNSET` (`i64::MIN`) encodes `None` (`8 B` vs `Option<i64>`'s `16 B`).
    audio_origin_ns: i64,
    last_audio_clk_ns: u64,
    last_audio_update: Instant,
    last_master_ns: u64,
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
        let now = Instant::now();
        Self {
            start_instant: now,
            base_offset_ns: 0,
            audio_origin_ns: AUDIO_ORIGIN_UNSET,
            last_audio_clk_ns: 0,
            last_audio_update: now,
            last_master_ns: 0,
            early_tolerance_ns: 4_000_000, // 4 ms window -> present on current vblank
            drop_threshold_ns: 45_000_000, // > 45 ms late -> drop frame
            presented_frames: 0,
            dropped_frames: 0,
        }
    }

    /// Resets playback timeline origin (e.g. on seek or restart).
    pub fn reset(&mut self, offset_ns: i64) {
        let now = Instant::now();
        self.start_instant = now;
        self.base_offset_ns = offset_ns;
        self.audio_origin_ns = AUDIO_ORIGIN_UNSET;
        self.last_audio_clk_ns = 0;
        self.last_audio_update = now;
        self.last_master_ns = offset_ns.max(0) as u64;
    }

    /// Rebases the master clock so `master_clock_ns(audio)` equals `media_pts_ns` right now
    /// (essential on stream startup, resume from pause, or seek to avoid false late-frame drops).
    pub fn rebase(&mut self, audio: Option<&dyn AudioBackend>, media_pts_ns: u64) {
        let now = Instant::now();
        self.start_instant = now;
        self.base_offset_ns = media_pts_ns.min(i64::MAX as u64) as i64;
        self.last_master_ns = media_pts_ns;
        if let Some(clk) = audio
            .map(AudioBackend::playback_clock_ns)
            .filter(|&c| c > 0)
        {
            self.audio_origin_ns = ((clk.min(i64::MAX as u64) as i64)
                .saturating_sub(self.base_offset_ns))
            .max(AUDIO_ORIGIN_UNSET + 1);
            self.last_audio_clk_ns = clk;
            self.last_audio_update = now;
        } else {
            self.audio_origin_ns = AUDIO_ORIGIN_UNSET;
            self.last_audio_clk_ns = 0;
            self.last_audio_update = now;
        }
    }

    /// Reads current master clock in nanoseconds from `audio`, smoothly interpolating between
    /// discrete `PipeWire` hardware quanta so video stays locked at 60/120 FPS without jitter.
    pub fn master_clock_ns(&mut self, audio: Option<&dyn AudioBackend>) -> u64 {
        let now = Instant::now();
        let wall = now
            .saturating_duration_since(self.start_instant)
            .as_nanos()
            .min(i64::MAX as u128) as i64;
        let wall_pts = (wall + self.base_offset_ns).max(0);

        if let Some(a) = audio {
            let clk = a.playback_clock_ns();
            if clk > 0 {
                let clk_i = clk.min(i64::MAX as u64) as i64;
                let origin = if self.audio_origin_ns == AUDIO_ORIGIN_UNSET {
                    let o = clk_i.saturating_sub(wall_pts).max(AUDIO_ORIGIN_UNSET + 1);
                    self.audio_origin_ns = o;
                    self.last_audio_clk_ns = clk;
                    self.last_audio_update = now;
                    o
                } else {
                    self.audio_origin_ns
                };
                if clk != self.last_audio_clk_ns {
                    self.last_audio_clk_ns = clk;
                    self.last_audio_update = now;
                }
                // Interpolate smoothly between hardware audio callbacks (clamped to 120 ms max).
                let interp_ns = now
                    .saturating_duration_since(self.last_audio_update)
                    .as_nanos()
                    .min(120_000_000) as i64;
                let candidate = ((clk_i - origin) + interp_ns).max(0) as u64;
                // Keep clock monotonic if a hardware callback arrives slightly early.
                let monotonic = candidate.max(self.last_master_ns);
                self.last_master_ns = monotonic;
                return monotonic;
            }
        }
        let monotonic = (wall_pts as u64).max(self.last_master_ns);
        self.last_master_ns = monotonic;
        monotonic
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
    use iney_audio::{AudioSpec, StreamDirection};
    use std::io;

    struct FakeAudioClock(u64);
    impl AudioBackend for FakeAudioClock {
        fn open_stream(&mut self, _: StreamDirection, _: AudioSpec) -> io::Result<()> {
            Ok(())
        }
        fn write_interleaved_f32(&mut self, s: &[f32]) -> usize {
            s.len()
        }
        fn playback_clock_ns(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn av_sync_decides_wait_present_and_drop_accurately() {
        let mut sync = AvSyncClock::new();
        assert_eq!(
            sync.evaluate(100_000_000, 97_000_000),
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

    #[test]
    fn av_sync_rebase_and_late_audio_clock_handoff_never_jump_or_drop() {
        let mut sync = AvSyncClock::new();
        // Simulate PipeWire already having processed 200ms of startup silence before loop begins.
        let mut fake = FakeAudioClock(200_000_000);
        sync.rebase(Some(&fake), 0);
        assert!(sync.master_clock_ns(Some(&fake)) < 2_000_000);

        // Inter-quantum interpolation: even if PipeWire quantum pauses for 20ms, clock advances smoothly!
        std::thread::sleep(Duration::from_millis(20));
        let interp = sync.master_clock_ns(Some(&fake));
        assert!(
            (18_000_000..=60_000_000).contains(&interp),
            "expected smooth ~20ms interpolation, got {interp} ns"
        );
        sync.rebase(Some(&fake), 0);

        // Advance audio clock smoothly across 60 frames at 60 FPS -> 0 drops!
        for frame in 0..60_u64 {
            let pts = frame * 16_666_667;
            fake.0 = 200_000_000 + pts;
            let master = sync.master_clock_ns(Some(&fake));
            assert_eq!(sync.evaluate(pts, master), FrameDecision::PresentNow);
        }
        assert_eq!(sync.presented_frames(), 60);
        assert_eq!(sync.dropped_frames(), 0);

        // Simulate 5-second pause where audio stream kept running silence, then rebase on resume.
        fake.0 += 5_000_000_000;
        let resume_pts = 60 * 16_666_667;
        sync.rebase(Some(&fake), resume_pts);
        let master = sync.master_clock_ns(Some(&fake));
        assert_eq!(sync.evaluate(resume_pts, master), FrameDecision::PresentNow);
        assert_eq!(sync.dropped_frames(), 0);
    }
}
