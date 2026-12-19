//! RFC 9000 / RFC 9114 HTTP/3 (QUIC) variable-length integer codec, frame encoding,
//! and transport configuration contract.

use std::io;
use std::time::Duration;

/// HTTP/3 frame types (RFC 9114 §7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u64)]
pub enum H3FrameType {
    Data = 0x00,
    Headers = 0x01,
    CancelPush = 0x03,
    Settings = 0x04,
    PushPromise = 0x05,
    GoAway = 0x07,
    MaxPushId = 0x0D,
}

/// Encodes an RFC 9000 §16 QUIC variable-length integer (`0..2^62`).
pub fn encode_quic_varint(val: u64, out: &mut Vec<u8>) -> io::Result<()> {
    if val < (1 << 6) {
        out.push(val as u8);
    } else if val < (1 << 14) {
        let v = (val as u16) | 0x4000;
        out.extend_from_slice(&v.to_be_bytes());
    } else if val < (1 << 30) {
        let v = (val as u32) | 0x8000_0000;
        out.extend_from_slice(&v.to_be_bytes());
    } else if val < (1 << 62) {
        let v = val | 0xC000_0000_0000_0000;
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "QUIC varint overflow (>= 2^62)",
        ));
    }
    Ok(())
}

/// Decodes an RFC 9000 §16 QUIC variable-length integer, returning `(value, bytes_consumed)`.
pub fn decode_quic_varint(buf: &[u8]) -> io::Result<(u64, usize)> {
    let first = *buf
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "empty varint"))?;
    let prefix = first >> 6;
    let len = 1_usize << prefix;
    if buf.len() < len {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated QUIC varint",
        ));
    }
    let mut val = u64::from(first & 0x3F);
    for &b in &buf[1..len] {
        val = (val << 8) | u64::from(b);
    }
    Ok((val, len))
}

/// Encodes an HTTP/3 frame (`type` varint + `length` varint + `payload`).
pub fn encode_h3_frame(frame_type: H3FrameType, payload: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(16 + payload.len());
    encode_quic_varint(frame_type as u64, &mut out)?;
    encode_quic_varint(payload.len() as u64, &mut out)?;
    out.extend_from_slice(payload);
    Ok(out)
}

/// Configuration for QUIC / HTTP/3 endpoints (0-RTT, congestion control, idle timeout).
#[derive(Debug, Clone)]
pub struct Http3Config {
    pub idle_timeout: Duration,
    pub max_concurrent_bidi_streams: u32,
    pub enable_zero_rtt: bool,
}

impl Default for Http3Config {
    fn default() -> Self {
        Self {
            idle_timeout: Duration::from_secs(30),
            max_concurrent_bidi_streams: 100,
            enable_zero_rtt: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quic_varint_and_h3_frame_roundtrip_all_widths() {
        for &n in &[0_u64, 37, 15_293, 494_878_333, 151_288_809_941_952_652] {
            let mut buf = Vec::new();
            encode_quic_varint(n, &mut buf).expect("encode");
            let (decoded, used) = decode_quic_varint(&buf).expect("decode");
            assert_eq!(decoded, n);
            assert_eq!(used, buf.len());
        }

        let frame = encode_h3_frame(H3FrameType::Data, b"hello h3").expect("h3 frame");
        let (ftype, o1) = decode_quic_varint(&frame).expect("ftype");
        let (flen, o2) = decode_quic_varint(&frame[o1..]).expect("flen");
        assert_eq!(ftype, H3FrameType::Data as u64);
        assert_eq!(flen, 8);
        assert_eq!(&frame[o1 + o2..], b"hello h3");
    }
}
