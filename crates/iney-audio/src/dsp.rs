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

        let in_frames_f = in_frames as f64;
        let est_frames = (((in_frames_f - self.phase).max(0.0) / self.ratio).ceil() as usize) + 1;
        output.reserve(est_frames * ch);

        // Peel the initial boundary (`self.phase < 1.0`) where `s0` reads from `prev_frame`.
        let prev = &self.prev_frame[..ch];
        let first_in = &input[..ch];
        while self.phase < 1.0 && self.phase < in_frames_f {
            let frac = self.phase as f32;
            for (&s0, &s1) in prev.iter().zip(first_in.iter()) {
                output.push(s0 + (s1 - s0) * frac);
            }
            self.phase += self.ratio;
        }

        // Main loop: `1.0 <= self.phase < in_frames_f`, so `idx - 1` and `idx` are always in bounds.
        let ratio = self.ratio;
        let mut phase = self.phase;
        match ch {
            1 => {
                while phase < in_frames_f {
                    let idx = phase as usize;
                    let frac = (phase - idx as f64) as f32;
                    let s0 = input[idx - 1];
                    let s1 = input[idx];
                    output.push(s0 + (s1 - s0) * frac);
                    phase += ratio;
                }
            }
            2 => {
                while phase < in_frames_f {
                    let idx = phase as usize;
                    let frac = (phase - idx as f64) as f32;
                    let base = (idx - 1) * 2;
                    let seg = &input[base..base + 4];
                    output.push(seg[0] + (seg[2] - seg[0]) * frac);
                    output.push(seg[1] + (seg[3] - seg[1]) * frac);
                    phase += ratio;
                }
            }
            _ => {
                while phase < in_frames_f {
                    let idx = phase as usize;
                    let frac = (phase - idx as f64) as f32;
                    let f0 = &input[(idx - 1) * ch..idx * ch];
                    let f1 = &input[idx * ch..(idx + 1) * ch];
                    for (&s0, &s1) in f0.iter().zip(f1.iter()) {
                        output.push(s0 + (s1 - s0) * frac);
                    }
                    phase += ratio;
                }
            }
        }
        self.phase = phase - in_frames_f;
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
        let (chunks, tail) = samples.as_chunks::<8>();
        let mut sq_acc = [0.0_f32; 8];
        let mut pk_acc = [0.0_f32; 8];
        for chunk in chunks {
            for i in 0..8 {
                let s = chunk[i];
                sq_acc[i] += s * s;
                pk_acc[i] = pk_acc[i].max(s.abs());
            }
        }
        let mut sum_sq = (sq_acc[0] + sq_acc[1])
            + (sq_acc[2] + sq_acc[3])
            + (sq_acc[4] + sq_acc[5])
            + (sq_acc[6] + sq_acc[7]);
        let mut peak = pk_acc.into_iter().fold(0.0_f32, f32::max);
        for &s in tail {
            peak = peak.max(s.abs());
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
