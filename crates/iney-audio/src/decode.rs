//! Pure-Rust audio file & stream decoding powered by `symphonia` (AAC, FLAC, MP3, Vorbis, WAV/PCM).

use std::io::{self, Cursor};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::registry::CodecRegistry;
use symphonia::core::errors::Error as SymphError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;

use crate::AudioSpec;

/// Decoded interleaved `f32` PCM audio track.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub spec: AudioSpec,
    pub samples: Vec<f32>,
}

/// Decodes an in-memory audio container (WAV, FLAC, MP3, Ogg/Vorbis, MP4/AAC, MKV) into
/// interleaved `f32` PCM samples using pure-Rust `symphonia`.
pub fn decode_audio_bytes(
    bytes: Vec<u8>,
    extension_hint: Option<&str>,
) -> io::Result<DecodedAudio> {
    let mss = MediaSourceStream::new(
        Box::new(Cursor::new(bytes)),
        MediaSourceStreamOptions::default(),
    );
    let mut hint = Hint::new();
    if let Some(ext) = extension_hint {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("symphonia probe: {e}")))?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no audio track found"))?;
    let track_id = track.id;
    let codec_params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing audio codec params"))?
        .clone();

    let sample_rate = codec_params.sample_rate.unwrap_or(48_000);
    let channels = codec_params
        .channels
        .as_ref()
        .map_or(2_u16, |c| c.count() as u16);

    let registry: &CodecRegistry = symphonia::default::get_codecs();
    let mut decoder = registry
        .make_audio_decoder(&codec_params, &AudioDecoderOptions::default())
        .map_err(|e| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                format!("symphonia decoder: {e}"),
            )
        })?;

    let mut samples = Vec::new();
    let mut chunk = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(pkt)) => pkt,
            Ok(None) | Err(SymphError::IoError(_)) => break,
            Err(e) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("symphonia packet: {e}"),
                ));
            }
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                chunk.clear();
                buf.copy_to_vec_interleaved::<f32>(&mut chunk);
                samples.extend_from_slice(&chunk);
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

    Ok(DecodedAudio {
        spec: AudioSpec {
            sample_rate,
            channels,
        },
        samples,
    })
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
}
