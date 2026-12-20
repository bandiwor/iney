//! Low-latency zero-legacy audio playback & capture (`PipeWire` on Linux, WASAPI on Windows;
//! contracts for `CoreAudio` / `AAudio`) with lock-free SPSC ring buffers, DSP, and `symphonia` codecs.

pub mod decode;
pub mod dsp;
#[cfg(target_os = "linux")]
pub mod pipewire;
pub mod ringbuf;
pub mod stream;
pub mod stubs;
pub mod wasapi;

use std::io;
use std::sync::Arc;

pub use decode::{
    AudioDecoderStream, DecodeLimits, DecodedAudio, decode_audio_bytes,
    decode_audio_bytes_with_limits, encode_wav_pcm16,
};
pub use dsp::{AtomicLevelMeter, LinearResampler};
#[cfg(target_os = "linux")]
pub use pipewire::PipeWireBackend;
pub use ringbuf::{RingConsumer, RingProducer, spsc_ring};
pub use stream::{AudioStreamBuffer, AudioStreamConfig, AudioStreamStats};
pub use stubs::{AAudioBackend, CoreAudioBackend, NullAudioBackend};
pub use wasapi::WasapiBackend;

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

/// Unified native audio engine that prefers `PipeWire` on Linux and WASAPI on Windows,
/// falling back gracefully to a deterministic null clock in headless environments.
#[derive(Debug)]
pub enum NativeAudio {
    #[cfg(target_os = "linux")]
    PipeWire(Box<PipeWireBackend>),
    #[cfg(target_os = "windows")]
    Wasapi(Box<WasapiBackend>),
    Null(NullAudioBackend),
}

impl NativeAudio {
    /// Opens the best available native audio output stream for `spec`.
    pub fn open_default_output(spec: AudioSpec) -> Self {
        #[cfg(target_os = "linux")]
        if let Ok(mut pw) = PipeWireBackend::new()
            && pw.open_stream(StreamDirection::Output, spec).is_ok()
        {
            return Self::PipeWire(Box::new(pw));
        }
        #[cfg(target_os = "windows")]
        {
            let mut wasapi = WasapiBackend::new();
            if wasapi.open_stream(StreamDirection::Output, spec).is_ok() {
                return Self::Wasapi(Box::new(wasapi));
            }
        }
        let mut null = NullAudioBackend::new();
        let _ = null.open_stream(StreamDirection::Output, spec);
        Self::Null(null)
    }

    pub fn backend_name(&self) -> &'static str {
        match self {
            #[cfg(target_os = "linux")]
            Self::PipeWire(_) => "PipeWire Native",
            #[cfg(target_os = "windows")]
            Self::Wasapi(_) => "WASAPI Native",
            Self::Null(_) => "Headless Null Audio",
        }
    }

    pub fn level_meter(&self) -> Arc<AtomicLevelMeter> {
        match self {
            #[cfg(target_os = "linux")]
            Self::PipeWire(pw) => pw.level_meter(),
            #[cfg(target_os = "windows")]
            Self::Wasapi(w) => w.level_meter(),
            Self::Null(n) => n.level_meter(),
        }
    }
}

impl AudioBackend for NativeAudio {
    fn open_stream(&mut self, direction: StreamDirection, spec: AudioSpec) -> io::Result<()> {
        match self {
            #[cfg(target_os = "linux")]
            Self::PipeWire(pw) => pw.open_stream(direction, spec),
            #[cfg(target_os = "windows")]
            Self::Wasapi(w) => w.open_stream(direction, spec),
            Self::Null(n) => n.open_stream(direction, spec),
        }
    }

    fn write_interleaved_f32(&mut self, samples: &[f32]) -> usize {
        match self {
            #[cfg(target_os = "linux")]
            Self::PipeWire(pw) => pw.write_interleaved_f32(samples),
            #[cfg(target_os = "windows")]
            Self::Wasapi(w) => w.write_interleaved_f32(samples),
            Self::Null(n) => n.write_interleaved_f32(samples),
        }
    }

    fn playback_clock_ns(&self) -> u64 {
        match self {
            #[cfg(target_os = "linux")]
            Self::PipeWire(pw) => pw.playback_clock_ns(),
            #[cfg(target_os = "windows")]
            Self::Wasapi(w) => w.playback_clock_ns(),
            Self::Null(n) => n.playback_clock_ns(),
        }
    }
}
