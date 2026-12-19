//! Deterministic headless/null audio backend plus cross-platform backend contracts
//! (WASAPI on Windows, `CoreAudio` on macOS, `AAudio` on Android).

use std::io;
use std::sync::Arc;
use std::time::Instant;

use crate::dsp::AtomicLevelMeter;
use crate::{AudioBackend, AudioSpec, StreamDirection};

/// Deterministic software/headless audio sink with monotonic playback clock and live VU metering.
#[derive(Debug)]
pub struct NullAudioBackend {
    spec: AudioSpec,
    started_at: Option<Instant>,
    level: Arc<AtomicLevelMeter>,
}

impl Default for NullAudioBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl NullAudioBackend {
    pub fn new() -> Self {
        Self {
            spec: AudioSpec::default(),
            started_at: None,
            level: Arc::new(AtomicLevelMeter::new()),
        }
    }

    pub fn level_meter(&self) -> Arc<AtomicLevelMeter> {
        Arc::clone(&self.level)
    }
}

impl AudioBackend for NullAudioBackend {
    fn open_stream(&mut self, _direction: StreamDirection, spec: AudioSpec) -> io::Result<()> {
        self.spec = spec;
        self.started_at = Some(Instant::now());
        Ok(())
    }

    fn write_interleaved_f32(&mut self, samples: &[f32]) -> usize {
        self.level.observe(samples);
        samples.len()
    }

    fn playback_clock_ns(&self) -> u64 {
        self.started_at.map_or(0, |t| {
            t.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64
        })
    }
}

/// Windows WASAPI low-latency shared/exclusive backend contract.
#[derive(Debug, Default)]
pub struct WasapiBackend;

impl AudioBackend for WasapiBackend {
    fn open_stream(&mut self, _direction: StreamDirection, _spec: AudioSpec) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "WASAPI audio backend is only available on Windows",
        ))
    }

    fn write_interleaved_f32(&mut self, _samples: &[f32]) -> usize {
        0
    }

    fn playback_clock_ns(&self) -> u64 {
        0
    }
}

/// macOS `CoreAudio` `AudioUnit` backend contract.
#[derive(Debug, Default)]
pub struct CoreAudioBackend;

impl AudioBackend for CoreAudioBackend {
    fn open_stream(&mut self, _direction: StreamDirection, _spec: AudioSpec) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "CoreAudio backend is only available on macOS",
        ))
    }

    fn write_interleaved_f32(&mut self, _samples: &[f32]) -> usize {
        0
    }

    fn playback_clock_ns(&self) -> u64 {
        0
    }
}

/// Android NDK `AAudio` low-latency backend contract.
#[derive(Debug, Default)]
pub struct AAudioBackend;

impl AudioBackend for AAudioBackend {
    fn open_stream(&mut self, _direction: StreamDirection, _spec: AudioSpec) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AAudio backend is only available on Android",
        ))
    }

    fn write_interleaved_f32(&mut self, _samples: &[f32]) -> usize {
        0
    }

    fn playback_clock_ns(&self) -> u64 {
        0
    }
}
