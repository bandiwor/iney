//! Real-time DSP utilities: linear interleaved sample-rate converter and lock-free VU level meter.

use std::sync::atomic::{AtomicU32, Ordering};

/// Lightweight interleaved linear resampler (zero allocations per block once `out` is reused).
#[derive(Debug, Clone)]
pub struct LinearResampler {
    channels: usize,
    ratio: f64,
    phase: f64,
    prev_frame: Vec<f32>,
}

impl LinearResampler {
    pub fn new(src_rate: u32, dst_rate: u32, channels: u16) -> Self {
        let ch = (channels as usize).max(1);
        let ratio = f64::from(src_rate.max(1)) / f64::from(dst_rate.max(1));
        Self {
            channels: ch,
            ratio,
            phase: 0.0,
            prev_frame: vec![0.0; ch],
        }
    }

    /// Resamples interleaved `input` frames into `output` (appending), preserving continuity.
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        let ch = self.channels;
        let in_frames = input.len() / ch;
        if in_frames == 0 {
            return;
        }
        if (self.ratio - 1.0).abs() < 1e-6 {
            output.extend_from_slice(&input[..in_frames * ch]);
            self.prev_frame
                .copy_from_slice(&input[(in_frames - 1) * ch..in_frames * ch]);
            return;
        }

        while self.phase < in_frames as f64 {
            let idx_f = self.phase.floor();
            let frac = (self.phase - idx_f) as f32;
            let idx = idx_f as isize;
            for c in 0..ch {
                let s0 = if idx <= 0 {
                    self.prev_frame[c]
                } else {
                    input[((idx - 1) as usize) * ch + c]
                };
                let s1 = input[(idx.max(0) as usize).min(in_frames - 1) * ch + c];
                output.push(s0 + (s1 - s0) * frac);
            }
            self.phase += self.ratio;
        }
        self.phase -= in_frames as f64;
        self.prev_frame
            .copy_from_slice(&input[(in_frames - 1) * ch..in_frames * ch]);
    }
}

/// Lock-free atomic peak & RMS level meter safe to update from real-time audio callbacks.
#[derive(Debug, Default)]
pub struct AtomicLevelMeter {
    rms_bits: AtomicU32,
    peak_bits: AtomicU32,
}

impl AtomicLevelMeter {
    pub const fn new() -> Self {
        Self {
            rms_bits: AtomicU32::new(0),
            peak_bits: AtomicU32::new(0),
        }
    }

    /// Computes block RMS and peak in `[0.0..1.0]` with zero allocations.
    pub fn observe(&self, samples: &[f32]) {
        if samples.is_empty() {
            return;
        }
        let mut sum_sq = 0.0_f32;
        let mut peak = 0.0_f32;
        for &s in samples {
            let a = s.abs();
            if a > peak {
                peak = a;
            }
            sum_sq += s * s;
        }
        let rms = (sum_sq / (samples.len() as f32)).sqrt().clamp(0.0, 1.0);
        self.rms_bits.store(rms.to_bits(), Ordering::Relaxed);
        self.peak_bits
            .store(peak.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }

    /// Current linear RMS amplitude in `[0.0..=1.0]`.
    #[inline]
    pub fn rms(&self) -> f32 {
        f32::from_bits(self.rms_bits.load(Ordering::Relaxed))
    }

    /// Current linear peak amplitude in `[0.0..=1.0]`.
    #[inline]
    pub fn peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_scales_frame_count_and_level_meter_measures_sine() {
        let mut src = Vec::with_capacity(4410 * 2);
        for i in 0..4410 {
            let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 44_100.0).sin() * 0.5;
            src.push(s);
            src.push(s);
        }
        let mut resampler = LinearResampler::new(44_100, 48_000, 2);
        let mut dst = Vec::new();
        resampler.process(&src, &mut dst);
        let out_frames = dst.len() / 2;
        assert!(
            (4795..=4805).contains(&out_frames),
            "expected ~4800 frames, got {out_frames}"
        );

        let meter = AtomicLevelMeter::new();
        meter.observe(&dst);
        assert!((meter.peak() - 0.5).abs() < 0.03);
        assert!((meter.rms() - 0.3535).abs() < 0.03);
    }
}
