//! Pure-Rust audio file & stream decoding powered by `symphonia` (AAC, FLAC, MP3, Vorbis, WAV/PCM).

use std::io::{self, Cursor};
use std::time::Duration;

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

use crate::AudioSpec;

/// Defensive resource limits enforced while decoding untrusted audio containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DecodeLimits {
    /// Maximum audio channel count (default: `8` — up to 7.1 surround).
    pub max_channels: u16,
    /// Maximum sample rate in Hz (default: `384_000` Hz).
    pub max_sample_rate: u32,
    /// Maximum total interleaved `f32` samples buffered by [`decode_audio_bytes_with_limits`]
    /// (default: 10 minutes of 48 kHz stereo ≈ 57.6M samples).
    pub max_samples: usize,
    /// Optional maximum decoded audio duration for [`decode_audio_bytes_with_limits`]
    /// (default: 10 minutes).
    pub max_duration: Option<Duration>,
}

impl Default for DecodeLimits {
    fn default() -> Self {
        Self {
            max_channels: 8,
            max_sample_rate: 384_000,
            max_samples: 48_000 * 2 * 60 * 10,
            max_duration: Some(Duration::from_secs(600)),
        }
    }
}

/// Decoded interleaved `f32` PCM audio track.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub spec: AudioSpec,
    pub samples: Vec<f32>,
}

/// Streaming packet-by-packet audio decoder (constant memory regardless of file duration).
pub struct AudioDecoderStream {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    spec: AudioSpec,
}

impl std::fmt::Debug for AudioDecoderStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioDecoderStream")
            .field("spec", &self.spec)
            .field("track_id", &self.track_id)
            .finish_non_exhaustive()
    }
}

impl AudioDecoderStream {
    /// Opens a streaming audio decoder from in-memory container bytes using default channel and
    /// sample-rate sanity limits.
    pub fn from_bytes(bytes: Vec<u8>, extension_hint: Option<&str>) -> io::Result<Self> {
        Self::from_source(
            Box::new(Cursor::new(bytes)),
            extension_hint,
            DecodeLimits::default(),
        )
    }

    /// Opens a streaming audio decoder from any `symphonia` [`MediaSource`] enforcing `limits`
    /// on channel count and sample rate.
    pub fn from_source(
        source: Box<dyn MediaSource>,
        extension_hint: Option<&str>,
        limits: DecodeLimits,
    ) -> io::Result<Self> {
        let mss = MediaSourceStream::new(source, MediaSourceStreamOptions::default());
        let mut hint = Hint::new();
        if let Some(ext) = extension_hint {
            hint.with_extension(ext);
        }

        let format = symphonia::default::get_probe()
            .probe(
                &hint,
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidData, format!("symphonia probe: {e}"))
            })?;

        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no audio track found"))?;
        let track_id = track.id;
        let codec_params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing audio codec params")
            })?
            .clone();

        let sample_rate = codec_params.sample_rate.unwrap_or(48_000);
        let raw_channels = codec_params
            .channels
            .as_ref()
            .map_or(2_usize, symphonia::core::audio::Channels::count);
        let channels = u16::try_from(raw_channels).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "audio channel count overflow")
        })?;
        if sample_rate == 0 || sample_rate > limits.max_sample_rate {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "audio sample rate {sample_rate} Hz outside allowed range (1..={})",
                    limits.max_sample_rate
                ),
            ));
        }
        if channels == 0 || channels > limits.max_channels {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "audio channel count {channels} outside allowed range (1..={})",
                    limits.max_channels
                ),
            ));
        }

        let registry: &CodecRegistry = symphonia::default::get_codecs();
        let decoder = registry
            .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
            .map_err(|e| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("symphonia decoder: {e}"),
                )
            })?;

        Ok(Self {
            format,
            decoder,
            track_id,
            spec: AudioSpec {
                sample_rate,
                channels,
            },
        })
    }

    /// Returns the decoded stream's sample rate and channel count.
    pub const fn spec(&self) -> AudioSpec {
        self.spec
    }

    /// Decodes the next audio packet into `out` (cleared first).
    ///
    /// Returns `Ok(true)` when samples were written into `out`, or `Ok(false)` at end of stream.
    pub fn next_chunk(&mut self, out: &mut Vec<f32>) -> io::Result<bool> {
        out.clear();
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(pkt)) => pkt,
                Ok(None) | Err(SymphError::IoError(_)) => return Ok(false),
                Err(e) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("symphonia packet: {e}"),
                    ));
                }
            };
            if packet.track_id != self.track_id {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    buf.copy_to_vec_interleaved::<f32>(out);
                    if !out.is_empty() {
                        return Ok(true);
                    }
                }
                Err(SymphError::DecodeError(_)) => {}
                Err(e) => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("symphonia decode: {e}"),
                    ));
                }
            }
        }
    }
}

/// Decodes an in-memory audio container (WAV, FLAC, MP3, Ogg/Vorbis, MP4/AAC, MKV) into
/// interleaved `f32` PCM samples using pure-Rust `symphonia` with [`DecodeLimits::default`].
pub fn decode_audio_bytes(
    bytes: Vec<u8>,
    extension_hint: Option<&str>,
) -> io::Result<DecodedAudio> {
    decode_audio_bytes_with_limits(bytes, extension_hint, DecodeLimits::default())
}

/// Decodes an in-memory audio container into interleaved `f32` PCM samples while strictly
/// enforcing [`DecodeLimits`] (channels, sample rate, sample count, and duration).
///
/// For arbitrarily long tracks or streaming playback, prefer [`AudioDecoderStream`].
pub fn decode_audio_bytes_with_limits(
    bytes: Vec<u8>,
    extension_hint: Option<&str>,
    limits: DecodeLimits,
) -> io::Result<DecodedAudio> {
    let mut stream =
        AudioDecoderStream::from_source(Box::new(Cursor::new(bytes)), extension_hint, limits)?;
    let spec = stream.spec();
    let max_frames_by_duration: Option<u64> = limits.max_duration.map(|dur| {
        let secs_frames = dur.as_secs().saturating_mul(u64::from(spec.sample_rate));
        let nanos_frames =
            (u128::from(dur.subsec_nanos()) * u128::from(spec.sample_rate) / 1_000_000_000) as u64;
        secs_frames.saturating_add(nanos_frames)
    });

    let mut samples = Vec::new();
    let mut chunk = Vec::new();
    while stream.next_chunk(&mut chunk)? {
        let next_total = samples.len().saturating_add(chunk.len());
        if next_total > limits.max_samples {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "decoded audio exceeds max_samples budget ({next_total} > {})",
                    limits.max_samples
                ),
            ));
        }
        if let Some(max_frames) = max_frames_by_duration {
            let frames = (next_total as u64) / u64::from(spec.channels.max(1));
            if frames > max_frames {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!(
                        "decoded audio exceeds max_duration budget ({frames} > {max_frames} frames)"
                    ),
                ));
            }
        }
        samples.extend_from_slice(&chunk);
    }

    Ok(DecodedAudio { spec, samples })
}

/// Helper building a valid PCM16 WAV byte stream in memory (handy for tests & synth export).
pub fn encode_wav_pcm16(spec: AudioSpec, interleaved_f32: &[f32]) -> Vec<u8> {
    let data_bytes = (interleaved_f32.len() * 2) as u32;
    let riff_size = 36 + data_bytes;
    let byte_rate = spec.sample_rate * u32::from(spec.channels) * 2;
    let block_align = spec.channels * 2;

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes()); // PCM
    out.extend_from_slice(&spec.channels.to_le_bytes());
    out.extend_from_slice(&spec.sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in interleaved_f32 {
        let q = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symphonia_decodes_in_memory_wav_accurately() {
        let spec = AudioSpec {
            sample_rate: 48_000,
            channels: 2,
        };
        let mut pcm = Vec::with_capacity(480 * 2);
        for i in 0..480 {
            let s = (2.0 * std::f32::consts::PI * 440.0 * (i as f32) / 48_000.0).sin() * 0.4;
            pcm.push(s);
            pcm.push(-s);
        }
        let wav = encode_wav_pcm16(spec, &pcm);
        let decoded = decode_audio_bytes(wav, Some("wav")).expect("decode wav");
        assert_eq!(decoded.spec, spec);
        assert_eq!(decoded.samples.len(), pcm.len());
        assert!((decoded.samples[10] - pcm[10]).abs() < 0.002);
    }

    #[test]
    fn decode_limits_and_streaming_decoder_enforce_budgets() {
        let spec = AudioSpec {
            sample_rate: 48_000,
            channels: 2,
        };
        let pcm = vec![0.25_f32; 4_800 * 2]; // 100 ms stereo = 9,600 samples
        let wav = encode_wav_pcm16(spec, &pcm);

        // Enforce max_samples budget.
        let err_samples = decode_audio_bytes_with_limits(
            wav.clone(),
            Some("wav"),
            DecodeLimits {
                max_samples: 1_000,
                ..DecodeLimits::default()
            },
        )
        .expect_err("exceeding max_samples must fail");
        assert_eq!(err_samples.kind(), io::ErrorKind::InvalidData);

        // Enforce max_duration budget (50 ms < 100 ms).
        let err_dur = decode_audio_bytes_with_limits(
            wav.clone(),
            Some("wav"),
            DecodeLimits {
                max_duration: Some(Duration::from_millis(50)),
                ..DecodeLimits::default()
            },
        )
        .expect_err("exceeding max_duration must fail");
        assert_eq!(err_dur.kind(), io::ErrorKind::InvalidData);

        // Enforce max_channels budget (1 < 2).
        let err_ch = decode_audio_bytes_with_limits(
            wav.clone(),
            Some("wav"),
            DecodeLimits {
                max_channels: 1,
                ..DecodeLimits::default()
            },
        )
        .expect_err("exceeding max_channels must fail");
        assert_eq!(err_ch.kind(), io::ErrorKind::InvalidData);

        // AudioDecoderStream decodes incrementally in bounded chunks.
        let mut stream = AudioDecoderStream::from_bytes(wav, Some("wav")).expect("open stream");
        assert_eq!(stream.spec(), spec);
        let mut buf = Vec::new();
        let mut total = 0_usize;
        while stream.next_chunk(&mut buf).expect("next_chunk") {
            total += buf.len();
        }
        assert_eq!(total, pcm.len());
    }
}
