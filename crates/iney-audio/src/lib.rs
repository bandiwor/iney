//! Low-latency zero-legacy audio playback & capture (`PipeWire` on Linux; contracts for
//! WASAPI / `CoreAudio` / `AAudio`) with lock-free SPSC ring buffers and modern codecs.

use std::io;

/// Audio stream sample parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioSpec {
    pub sample_rate: u32,
    pub channels: u16,
}

impl Default for AudioSpec {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
        }
    }
}

/// Direction of an audio stream (playback or microphone capture for voice/calls).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamDirection {
    Output,
    Input,
}

/// Platform audio backend trait.
pub trait AudioBackend {
    fn open_stream(&mut self, direction: StreamDirection, spec: AudioSpec) -> io::Result<()>;
    fn write_interleaved_f32(&mut self, samples: &[f32]) -> usize;
    fn playback_clock_ns(&self) -> u64;
}
