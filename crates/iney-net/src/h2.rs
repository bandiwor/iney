//! RFC 9113 HTTP/2 binary framing, multiplexed stream connection engine with flow control,
//! and RFC 7541 HPACK static + dynamic table & Huffman header compression.

use std::collections::{HashMap, VecDeque};
use std::io::{self, Read, Write};

use crate::http::HttpResponse;

/// Official RFC 9113 HTTP/2 client connection preface.
pub const H2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Default RFC 9113 initial flow-control window size (65,535 bytes).
pub const H2_DEFAULT_WINDOW_SIZE: i64 = 65_535;
/// Default RFC 9113 maximum frame payload size (16,384 bytes).
pub const H2_DEFAULT_MAX_FRAME_SIZE: usize = 16_384;
/// Upper safety cap on a single inbound HTTP/2 frame payload (1 MiB).
const H2_HARD_MAX_FRAME_SIZE: usize = 1024 * 1024;
/// Default RFC 7541 HPACK dynamic table byte capacity.
pub const HPACK_DEFAULT_TABLE_SIZE: usize = 4096;

/// HTTP/2 frame type identifiers (RFC 9113 §6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum H2FrameType {
    Data = 0x0,
    Headers = 0x1,
    Priority = 0x2,
    RstStream = 0x3,
    Settings = 0x4,
    PushPromise = 0x5,
    Ping = 0x6,
    GoAway = 0x7,
    WindowUpdate = 0x8,
    Continuation = 0x9,
}

impl H2FrameType {
    pub fn from_u8(byte: u8) -> io::Result<Self> {
        match byte {
            0x0 => Ok(Self::Data),
            0x1 => Ok(Self::Headers),
            0x2 => Ok(Self::Priority),
            0x3 => Ok(Self::RstStream),
            0x4 => Ok(Self::Settings),
            0x5 => Ok(Self::PushPromise),
            0x6 => Ok(Self::Ping),
            0x7 => Ok(Self::GoAway),
            0x8 => Ok(Self::WindowUpdate),
            0x9 => Ok(Self::Continuation),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown HTTP/2 frame type: {other:#x}"),
            )),
        }
    }
}

/// 9-byte HTTP/2 binary frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H2FrameHeader {
    pub length: u32,
    pub frame_type: H2FrameType,
    pub flags: u8,
    pub stream_id: u32,
}

impl H2FrameHeader {
    pub const END_STREAM: u8 = 0x1;
    pub const ACK: u8 = 0x1;
    pub const END_HEADERS: u8 = 0x4;
    pub const PADDED: u8 = 0x8;
    pub const PRIORITY: u8 = 0x20;

    pub fn encode(&self) -> [u8; 9] {
        let sid = self.stream_id & 0x7FFF_FFFF;
        [
            ((self.length >> 16) & 0xFF) as u8,
            ((self.length >> 8) & 0xFF) as u8,
            (self.length & 0xFF) as u8,
            self.frame_type as u8,
            self.flags,
            ((sid >> 24) & 0xFF) as u8,
            ((sid >> 16) & 0xFF) as u8,
            ((sid >> 8) & 0xFF) as u8,
            (sid & 0xFF) as u8,
        ]
    }

    pub fn decode(bytes: [u8; 9]) -> io::Result<Self> {
        let length = (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2]);
        let frame_type = H2FrameType::from_u8(bytes[3])?;
        let flags = bytes[4];
        let stream_id = ((u32::from(bytes[5]) << 24)
            | (u32::from(bytes[6]) << 16)
            | (u32::from(bytes[7]) << 8)
            | u32::from(bytes[8]))
            & 0x7FFF_FFFF;
        Ok(Self {
            length,
            frame_type,
            flags,
            stream_id,
        })
    }
}

/// Complete HTTP/2 frame (header + payload bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct H2Frame {
    pub header: H2FrameHeader,
    pub payload: Vec<u8>,
}

impl H2Frame {
    pub fn settings(pairs: &[(u16, u32)]) -> Self {
        let mut payload = Vec::with_capacity(pairs.len() * 6);
        for &(id, val) in pairs {
            payload.extend_from_slice(&id.to_be_bytes());
            payload.extend_from_slice(&val.to_be_bytes());
        }
        Self {
            header: H2FrameHeader {
                length: payload.len() as u32,
                frame_type: H2FrameType::Settings,
                flags: 0,
                stream_id: 0,
            },
            payload,
        }
    }

    pub fn settings_ack() -> Self {
        Self {
            header: H2FrameHeader {
                length: 0,
                frame_type: H2FrameType::Settings,
                flags: H2FrameHeader::ACK,
                stream_id: 0,
            },
            payload: Vec::new(),
        }
    }

    pub fn ping(opaque: [u8; 8], ack: bool) -> Self {
        Self {
            header: H2FrameHeader {
                length: 8,
                frame_type: H2FrameType::Ping,
                flags: if ack { H2FrameHeader::ACK } else { 0 },
                stream_id: 0,
            },
            payload: opaque.to_vec(),
        }
    }

    pub fn window_update(stream_id: u32, increment: u32) -> Self {
        let inc = increment & 0x7FFF_FFFF;
        Self {
            header: H2FrameHeader {
                length: 4,
                frame_type: H2FrameType::WindowUpdate,
                flags: 0,
                stream_id,
            },
            payload: inc.to_be_bytes().to_vec(),
        }
    }

    pub fn rst_stream(stream_id: u32, error_code: u32) -> Self {
        Self {
            header: H2FrameHeader {
                length: 4,
                frame_type: H2FrameType::RstStream,
                flags: 0,
                stream_id,
            },
            payload: error_code.to_be_bytes().to_vec(),
        }
    }

    pub fn go_away(last_stream_id: u32, error_code: u32) -> Self {
        let mut payload = Vec::with_capacity(8);
        payload.extend_from_slice(&(last_stream_id & 0x7FFF_FFFF).to_be_bytes());
        payload.extend_from_slice(&error_code.to_be_bytes());
        Self {
            header: H2FrameHeader {
                length: 8,
                frame_type: H2FrameType::GoAway,
                flags: 0,
                stream_id: 0,
            },
            payload,
        }
    }

    pub fn headers(stream_id: u32, block: Vec<u8>, end_stream: bool, end_headers: bool) -> Self {
        let mut flags = 0;
        if end_stream {
            flags |= H2FrameHeader::END_STREAM;
        }
        if end_headers {
            flags |= H2FrameHeader::END_HEADERS;
        }
        Self {
            header: H2FrameHeader {
                length: block.len() as u32,
                frame_type: H2FrameType::Headers,
                flags,
                stream_id,
            },
            payload: block,
        }
    }

    pub fn continuation(stream_id: u32, block: Vec<u8>, end_headers: bool) -> Self {
        Self {
            header: H2FrameHeader {
                length: block.len() as u32,
                frame_type: H2FrameType::Continuation,
                flags: if end_headers {
                    H2FrameHeader::END_HEADERS
                } else {
                    0
                },
                stream_id,
            },
            payload: block,
        }
    }

    pub fn data(stream_id: u32, bytes: Vec<u8>, end_stream: bool) -> Self {
        Self {
            header: H2FrameHeader {
                length: bytes.len() as u32,
                frame_type: H2FrameType::Data,
                flags: if end_stream {
                    H2FrameHeader::END_STREAM
                } else {
                    0
                },
                stream_id,
            },
            payload: bytes,
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(9 + self.payload.len());
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn read_from<R: Read>(reader: &mut R) -> io::Result<Self> {
        let mut hdr_bytes = [0_u8; 9];
        reader.read_exact(&mut hdr_bytes)?;
        let header = H2FrameHeader::decode(hdr_bytes)?;
        let len = header.length as usize;
        if len > H2_HARD_MAX_FRAME_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("HTTP/2 frame payload exceeds hard safety limit ({len} bytes)"),
            ));
        }
        let mut payload = vec![0_u8; len];
        if len > 0 {
            reader.read_exact(&mut payload)?;
        }
        Ok(Self { header, payload })
    }

    pub fn write_to<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        writer.write_all(&self.header.encode())?;
        if !self.payload.is_empty() {
            writer.write_all(&self.payload)?;
        }
        Ok(())
    }
}

// =========================================================================
// RFC 7541 HPACK Static + Dynamic Table + Huffman Decoder
// =========================================================================

/// Complete 61-entry RFC 7541 Appendix A static table (1-based index = slice index + 1).
const HPACK_STATIC_TABLE: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];

/// RFC 7541 Appendix B canonical Huffman codes `(code, bit_len)` for bytes `0..=255`.
#[allow(clippy::unreadable_literal)]
const HUFFMAN_TABLE: [(u32, u8); 256] = [
    (0x1ff8, 13),
    (0x7fffd8, 23),
    (0xfffffe2, 28),
    (0xfffffe3, 28),
    (0xfffffe4, 28),
    (0xfffffe5, 28),
    (0xfffffe6, 28),
    (0xfffffe7, 28),
    (0xfffffe8, 28),
    (0xffffea, 24),
    (0x3ffffffc, 30),
    (0xfffffe9, 28),
    (0xfffffea, 28),
    (0x3ffffffd, 30),
    (0xfffffeb, 28),
    (0xfffffec, 28),
    (0xfffffed, 28),
    (0xfffffee, 28),
    (0xfffffef, 28),
    (0xffffff0, 28),
    (0xffffff1, 28),
    (0xffffff2, 28),
    (0x3ffffffe, 30),
    (0xffffff3, 28),
    (0xffffff4, 28),
    (0xffffff5, 28),
    (0xffffff6, 28),
    (0xffffff7, 28),
    (0xffffff8, 28),
    (0xffffff9, 28),
    (0xffffffa, 28),
    (0xffffffb, 28),
    (0x14, 6),
    (0x3f8, 10),
    (0x3f9, 10),
    (0xffa, 12),
    (0x1ff9, 13),
    (0x15, 6),
    (0xf8, 8),
    (0x7fa, 11),
    (0x3fa, 10),
    (0x3fb, 10),
    (0xf9, 8),
    (0x7fb, 11),
    (0xfa, 8),
    (0x16, 6),
    (0x17, 6),
    (0x18, 6),
    (0x0, 5),
    (0x1, 5),
    (0x2, 5),
    (0x19, 6),
    (0x1a, 6),
    (0x1b, 6),
    (0x1c, 6),
    (0x1d, 6),
    (0x1e, 6),
    (0x1f, 6),
    (0x5c, 7),
    (0xfb, 8),
    (0x7ffc, 15),
    (0x20, 6),
    (0xffb, 12),
    (0x3fc, 10),
    (0x1ffa, 13),
    (0x21, 6),
    (0x5d, 7),
    (0x5e, 7),
    (0x5f, 7),
    (0x60, 7),
    (0x61, 7),
    (0x62, 7),
    (0x63, 7),
    (0x64, 7),
    (0x65, 7),
    (0x66, 7),
    (0x67, 7),
    (0x68, 7),
    (0x69, 7),
    (0x6a, 7),
    (0x6b, 7),
    (0x6c, 7),
    (0x6d, 7),
    (0x6e, 7),
    (0x6f, 7),
    (0x70, 7),
    (0x71, 7),
    (0x72, 7),
    (0xfc, 8),
    (0x73, 7),
    (0xfd, 8),
    (0x1ffb, 13),
    (0x7fff0, 19),
    (0x1ffc, 13),
    (0x3ffc, 14),
    (0x22, 6),
    (0x7ffd, 15),
    (0x3, 5),
    (0x23, 6),
    (0x4, 5),
    (0x24, 6),
    (0x5, 5),
    (0x25, 6),
    (0x26, 6),
    (0x27, 6),
    (0x6, 5),
    (0x74, 7),
    (0x75, 7),
    (0x28, 6),
    (0x29, 6),
    (0x2a, 6),
    (0x7, 5),
    (0x2b, 6),
    (0x76, 7),
    (0x2c, 6),
    (0x8, 5),
    (0x9, 5),
    (0x2d, 6),
    (0x77, 7),
    (0x78, 7),
    (0x79, 7),
    (0x7a, 7),
    (0x7b, 7),
    (0x7ffe, 15),
    (0x7fc, 11),
    (0x3ffd, 14),
    (0x1ffd, 13),
    (0xffffffc, 28),
    (0xfffe6, 20),
    (0x3fffd2, 22),
    (0xfffe7, 20),
    (0xfffe8, 20),
    (0x3fffd3, 22),
    (0x3fffd4, 22),
    (0x3fffd5, 22),
    (0x7fffd9, 23),
    (0x3fffd6, 22),
    (0x7fffda, 23),
    (0x7fffdb, 23),
    (0x7fffdc, 23),
    (0x7fffdd, 23),
    (0x7fffde, 23),
    (0xffffeb, 24),
    (0x7fffdf, 23),
    (0xffffec, 24),
    (0xffffed, 24),
    (0x3fffd7, 22),
    (0x7fffe0, 23),
    (0xffffee, 24),
    (0x7fffe1, 23),
    (0x7fffe2, 23),
    (0x7fffe3, 23),
    (0x7fffe4, 23),
    (0x1fffdc, 21),
    (0x3fffd8, 22),
    (0x7fffe5, 23),
    (0x3fffd9, 22),
    (0x7fffe6, 23),
    (0x7fffe7, 23),
    (0xffffef, 24),
    (0x3fffda, 22),
    (0x1fffdd, 21),
    (0xfffe9, 20),
    (0x3fffdb, 22),
    (0x3fffdc, 22),
    (0x7fffe8, 23),
    (0x7fffe9, 23),
    (0x1fffde, 21),
    (0x7fffea, 23),
    (0x3fffdd, 22),
    (0x3fffde, 22),
    (0xfffff0, 24),
    (0x1fffdf, 21),
    (0x3fffdf, 22),
    (0x7fffeb, 23),
    (0x7fffec, 23),
    (0x1fffe0, 21),
    (0x1fffe1, 21),
    (0x3fffe0, 22),
    (0x1fffe2, 21),
    (0x7fffed, 23),
    (0x3fffe1, 22),
    (0x7fffee, 23),
    (0x7fffef, 23),
    (0xfffea, 20),
    (0x3fffe2, 22),
    (0x3fffe3, 22),
    (0x3fffe4, 22),
    (0x7ffff0, 23),
    (0x3fffe5, 22),
    (0x3fffe6, 22),
    (0x7ffff1, 23),
    (0x3ffffe0, 26),
    (0x3ffffe1, 26),
    (0xfffeb, 20),
    (0x7fff1, 19),
    (0x3fffe7, 22),
    (0x7ffff2, 23),
    (0x3fffe8, 22),
    (0x1ffffec, 25),
    (0x3ffffe2, 26),
    (0x3ffffe3, 26),
    (0x3ffffe4, 26),
    (0x7ffffde, 27),
    (0x7ffffdf, 27),
    (0x3ffffe5, 26),
    (0xfffff1, 24),
    (0x1ffffed, 25),
    (0x7fff2, 19),
    (0x1fffe3, 21),
    (0x3ffffe6, 26),
    (0x7ffffe0, 27),
    (0x7ffffe1, 27),
    (0x3ffffe7, 26),
    (0x7ffffe2, 27),
    (0xfffff2, 24),
    (0x1fffe4, 21),
    (0x1fffe5, 21),
    (0x3ffffe8, 26),
    (0x3ffffe9, 26),
    (0xffffffd, 28),
    (0x7ffffe3, 27),
    (0x7ffffe4, 27),
    (0x7ffffe5, 27),
    (0xfffec, 20),
    (0xfffff3, 24),
    (0xfffed, 20),
    (0x1fffe6, 21),
    (0x3fffe9, 22),
    (0x1fffe7, 21),
    (0x1fffe8, 21),
    (0x7ffff3, 23),
    (0x3fffea, 22),
    (0x3fffeb, 22),
    (0x1ffffee, 25),
    (0x1ffffef, 25),
    (0xfffff4, 24),
    (0xfffff5, 24),
    (0x3ffffea, 26),
    (0x7ffff4, 23),
    (0x3ffffeb, 26),
    (0x7ffffe6, 27),
    (0x3ffffec, 26),
    (0x3ffffed, 26),
    (0x7ffffe7, 27),
    (0x7ffffe8, 27),
    (0x7ffffe9, 27),
    (0x7ffffea, 27),
    (0x7ffffeb, 27),
    (0xffffffe, 28),
    (0x7ffffec, 27),
    (0x7ffffed, 27),
    (0x7ffffee, 27),
    (0x7ffffef, 27),
    (0x7fffff0, 27),
    (0x3ffffee, 26),
];

/// Encodes `input` using RFC 7541 Appendix B Huffman coding (MSB-first, 1-padded).
#[must_use]
pub fn hpack_huffman_encode(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len());
    let mut acc: u64 = 0;
    let mut bits: u8 = 0;
    for &byte in input {
        let (code, len) = HUFFMAN_TABLE[usize::from(byte)];
        acc = (acc << len) | u64::from(code);
        bits += len;
        while bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
        }
    }
    if bits > 0 {
        let pad = 8 - bits;
        let last = ((acc << pad) | ((1_u64 << pad) - 1)) & 0xFF;
        out.push(last as u8);
    }
    out
}

/// Decodes RFC 7541 Appendix B Huffman-coded bytes into raw octets.
pub fn hpack_huffman_decode(encoded: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(encoded.len() * 2);
    let mut acc: u64 = 0;
    let mut bits: u8 = 0;

    for &byte in encoded {
        acc = (acc << 8) | u64::from(byte);
        bits += 8;
        while bits >= 5 {
            let mut matched = false;
            for (sym, &(code, len)) in HUFFMAN_TABLE.iter().enumerate() {
                if len <= bits {
                    let shift = bits - len;
                    let candidate = ((acc >> shift) & ((1_u64 << len) - 1)) as u32;
                    if candidate == code {
                        out.push(sym as u8);
                        bits -= len;
                        acc &= (1_u64 << bits).wrapping_sub(1);
                        matched = true;
                        break;
                    }
                }
            }
            if !matched {
                break;
            }
        }
        if bits > 30 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid HPACK Huffman sequence",
            ));
        }
    }
    // RFC 7541 §5.2: trailing padding must be <= 7 bits and all 1s.
    if bits > 7 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid HPACK Huffman padding length",
        ));
    }
    let expected_pad = (1_u64 << bits) - 1;
    if (acc & expected_pad) != expected_pad {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid HPACK Huffman non-1 padding bits",
        ));
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct DynamicTable {
    entries: VecDeque<(String, String)>,
    current_size: usize,
    max_size: usize,
}

impl DynamicTable {
    fn new(max_size: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            current_size: 0,
            max_size,
        }
    }

    fn set_max_size(&mut self, max_size: usize) {
        self.max_size = max_size;
        self.evict();
    }

    fn insert(&mut self, name: String, value: String) {
        let entry_size = name.len() + value.len() + 32;
        if entry_size > self.max_size {
            self.entries.clear();
            self.current_size = 0;
            return;
        }
        self.current_size += entry_size;
        self.entries.push_front((name, value));
        self.evict();
    }

    fn evict(&mut self) {
        while self.current_size > self.max_size {
            if let Some((n, v)) = self.entries.pop_back() {
                self.current_size = self.current_size.saturating_sub(n.len() + v.len() + 32);
            } else {
                self.current_size = 0;
                break;
            }
        }
    }

    fn get(&self, one_based_index: usize) -> Option<(&str, &str)> {
        if one_based_index == 0 {
            return None;
        }
        if one_based_index <= HPACK_STATIC_TABLE.len() {
            return Some(HPACK_STATIC_TABLE[one_based_index - 1]);
        }
        let dyn_idx = one_based_index - HPACK_STATIC_TABLE.len() - 1;
        self.entries
            .get(dyn_idx)
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }

    fn find(&self, name: &str, value: &str) -> (Option<usize>, Option<usize>) {
        let mut name_only = None;
        for (i, &(sk, sv)) in HPACK_STATIC_TABLE.iter().enumerate() {
            if sk == name {
                if sv == value {
                    return (Some(i + 1), Some(i + 1));
                }
                if name_only.is_none() {
                    name_only = Some(i + 1);
                }
            }
        }
        for (i, (dk, dv)) in self.entries.iter().enumerate() {
            if dk == name {
                let idx = HPACK_STATIC_TABLE.len() + 1 + i;
                if dv == value {
                    return (Some(idx), Some(idx));
                }
                if name_only.is_none() {
                    name_only = Some(idx);
                }
            }
        }
        (None, name_only)
    }
}

/// Stateful RFC 7541 HPACK encoder with static + dynamic header table compression.
#[derive(Debug, Clone)]
pub struct HpackEncoder {
    table: DynamicTable,
    use_huffman: bool,
}

impl Default for HpackEncoder {
    fn default() -> Self {
        Self::new(HPACK_DEFAULT_TABLE_SIZE)
    }
}

impl HpackEncoder {
    #[must_use]
    pub fn new(max_table_size: usize) -> Self {
        Self {
            table: DynamicTable::new(max_table_size),
            use_huffman: false,
        }
    }

    #[must_use]
    pub const fn with_huffman(mut self, enabled: bool) -> Self {
        self.use_huffman = enabled;
        self
    }

    pub fn set_max_table_size(&mut self, max_size: usize) {
        self.table.set_max_size(max_size);
    }

    /// Encodes a slice of `(name, value)` header pairs into an HPACK header block fragment.
    pub fn encode(&mut self, headers: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::with_capacity(headers.len() * 24);
        for &(name, value) in headers {
            let sensitive = matches!(name, "authorization" | "cookie" | "proxy-authorization");
            let (exact, name_match) = self.table.find(name, value);
            if let Some(idx) = exact {
                hpack_encode_int(&mut out, 7, 0x80, idx);
            } else if sensitive {
                // Literal Header Field Never Indexed (`0001xxxx`).
                if let Some(nidx) = name_match {
                    hpack_encode_int(&mut out, 4, 0x10, nidx);
                } else {
                    out.push(0x10);
                    self.encode_str(&mut out, name.as_bytes());
                }
                self.encode_str(&mut out, value.as_bytes());
            } else {
                // Literal Header Field with Incremental Indexing (`01xxxxxx`).
                if let Some(nidx) = name_match {
                    hpack_encode_int(&mut out, 6, 0x40, nidx);
                } else {
                    out.push(0x40);
                    self.encode_str(&mut out, name.as_bytes());
                }
                self.encode_str(&mut out, value.as_bytes());
                self.table.insert(name.to_owned(), value.to_owned());
            }
        }
        out
    }

    fn encode_str(&self, out: &mut Vec<u8>, bytes: &[u8]) {
        if self.use_huffman {
            let huff = hpack_huffman_encode(bytes);
            if huff.len() < bytes.len() {
                hpack_encode_int(out, 7, 0x80, huff.len());
                out.extend_from_slice(&huff);
                return;
            }
        }
        hpack_encode_int(out, 7, 0x00, bytes.len());
        out.extend_from_slice(bytes);
    }
}

/// Stateful RFC 7541 HPACK decoder supporting static + dynamic tables and Huffman strings.
#[derive(Debug, Clone)]
pub struct HpackDecoder {
    table: DynamicTable,
    max_allowed_table_size: usize,
}

impl Default for HpackDecoder {
    fn default() -> Self {
        Self::new(HPACK_DEFAULT_TABLE_SIZE)
    }
}

impl HpackDecoder {
    #[must_use]
    pub fn new(max_table_size: usize) -> Self {
        Self {
            table: DynamicTable::new(max_table_size),
            max_allowed_table_size: max_table_size,
        }
    }

    /// Decodes a complete HPACK header block fragment into `(name, value)` pairs.
    pub fn decode(&mut self, block: &[u8]) -> io::Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        let mut pos = 0_usize;

        while pos < block.len() {
            let b = block[pos];
            if (b & 0x80) != 0 {
                // Indexed Header Field Representation (RFC 7541 §6.1)
                let (idx, used) = hpack_decode_int(&block[pos..], 7)?;
                pos += used;
                let (k, v) = self.table.get(idx).ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("invalid HPACK index {idx}"),
                    )
                })?;
                out.push((k.to_owned(), v.to_owned()));
            } else if (b & 0xC0) == 0x40 {
                // Literal Header Field with Incremental Indexing (§6.2.1)
                let (idx, used) = hpack_decode_int(&block[pos..], 6)?;
                pos += used;
                let name = self.resolve_name(idx, block, &mut pos)?;
                let value = decode_hpack_string(block, &mut pos)?;
                self.table.insert(name.clone(), value.clone());
                out.push((name, value));
            } else if (b & 0xE0) == 0x20 {
                // Dynamic Table Size Update (§6.3)
                let (new_size, used) = hpack_decode_int(&block[pos..], 5)?;
                pos += used;
                if new_size > self.max_allowed_table_size {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "HPACK dynamic table size update exceeds limit",
                    ));
                }
                self.table.set_max_size(new_size);
            } else {
                // Literal Without Indexing (0000xxxx) or Never Indexed (0001xxxx)
                let (idx, used) = hpack_decode_int(&block[pos..], 4)?;
                pos += used;
                let name = self.resolve_name(idx, block, &mut pos)?;
                let value = decode_hpack_string(block, &mut pos)?;
                out.push((name, value));
            }
        }
        Ok(out)
    }

    fn resolve_name(&self, idx: usize, block: &[u8], pos: &mut usize) -> io::Result<String> {
        if idx == 0 {
            decode_hpack_string(block, pos)
        } else {
            let (k, _) = self.table.get(idx).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid HPACK name index {idx}"),
                )
            })?;
            Ok(k.to_owned())
        }
    }
}

fn hpack_encode_int(out: &mut Vec<u8>, prefix_bits: u8, prefix_mask: u8, value: usize) {
    let max_prefix = (1_usize << prefix_bits) - 1;
    if value < max_prefix {
        out.push(prefix_mask | (value as u8));
    } else {
        out.push(prefix_mask | (max_prefix as u8));
        let mut rem = value - max_prefix;
        while rem >= 128 {
            out.push(((rem & 0x7F) | 0x80) as u8);
            rem >>= 7;
        }
        out.push(rem as u8);
    }
}

fn hpack_decode_int(buf: &[u8], prefix_bits: u8) -> io::Result<(usize, usize)> {
    let first = *buf
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "empty HPACK int"))?;
    let max_prefix = (1_usize << prefix_bits) - 1;
    let val = usize::from(first) & max_prefix;
    if val < max_prefix {
        return Ok((val, 1));
    }
    let mut result = max_prefix;
    let mut shift = 0_u32;
    let mut pos = 1_usize;
    loop {
        let byte = *buf
            .get(pos)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HPACK int"))?;
        pos += 1;
        if shift >= 28 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HPACK integer overflow",
            ));
        }
        result += usize::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Ok((result, pos));
        }
        shift += 7;
    }
}

fn decode_hpack_string(block: &[u8], pos: &mut usize) -> io::Result<String> {
    let first = *block
        .get(*pos)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HPACK string"))?;
    let huffman = (first & 0x80) != 0;
    let (len, used) = hpack_decode_int(&block[*pos..], 7)?;
    *pos += used;
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= block.len())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::UnexpectedEof, "truncated HPACK string body")
        })?;
    let raw = &block[*pos..end];
    *pos = end;
    let decoded = if huffman {
        hpack_huffman_decode(raw)?
    } else {
        raw.to_vec()
    };
    String::from_utf8(decoded)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 HPACK header string"))
}

/// Encodes request headers using RFC 7541 HPACK static indices + literal without indexing.
pub fn hpack_encode_request(method: &str, scheme: &str, authority: &str, path: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    match method {
        "GET" => out.push(0x82),  // static index 2
        "POST" => out.push(0x83), // static index 3
        other => hpack_literal(&mut out, ":method", other),
    }
    match scheme {
        "http" => out.push(0x86),  // static index 6
        "https" => out.push(0x87), // static index 7
        other => hpack_literal(&mut out, ":scheme", other),
    }
    if path == "/" {
        out.push(0x84); // static index 4
    } else {
        out.push(0x04);
        hpack_encode_int(&mut out, 7, 0x00, path.len());
        out.extend_from_slice(path.as_bytes());
    }
    out.push(0x01);
    hpack_encode_int(&mut out, 7, 0x00, authority.len());
    out.extend_from_slice(authority.as_bytes());
    out
}

fn hpack_literal(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(0x00);
    hpack_encode_int(out, 7, 0x00, name.len());
    out.extend_from_slice(name.as_bytes());
    hpack_encode_int(out, 7, 0x00, value.len());
    out.extend_from_slice(value.as_bytes());
}

// =========================================================================
// RFC 9113 HTTP/2 Multiplexed Stream Client
// =========================================================================

#[derive(Debug, Default)]
struct H2StreamBuffer {
    status: u16,
    headers: Vec<(String, String)>,
    header_fragments: Vec<u8>,
    body: Vec<u8>,
    headers_complete: bool,
    end_stream: bool,
    reset_error: Option<u32>,
}

/// Multiplexed RFC 9113 HTTP/2 client connection over any `Read + Write` stream (e.g. TLS ALPN `h2`
/// or plain TCP/h2c), supporting concurrent interleaved streams, flow control, `CONTINUATION`,
/// `PING`/`PONG`, `RST_STREAM`, and `GOAWAY`.
pub struct H2Client<S> {
    io: S,
    encoder: HpackEncoder,
    decoder: HpackDecoder,
    next_stream_id: u32,
    peer_max_frame_size: usize,
    peer_conn_window: i64,
    goaway_last_stream: Option<u32>,
    continuing_stream: Option<u32>,
    streams: HashMap<u32, H2StreamBuffer>,
}

impl<S> std::fmt::Debug for H2Client<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("H2Client")
            .field("next_stream_id", &self.next_stream_id)
            .field("active_streams", &self.streams.len())
            .field("peer_conn_window", &self.peer_conn_window)
            .finish_non_exhaustive()
    }
}

impl<S: Read + Write> H2Client<S> {
    /// Performs the RFC 9113 client connection preface and sends initial `SETTINGS`.
    pub fn handshake(mut io: S) -> io::Result<Self> {
        io.write_all(H2_CLIENT_PREFACE)?;
        // SETTINGS_ENABLE_PUSH(2)=0, SETTINGS_MAX_CONCURRENT_STREAMS(3)=128
        H2Frame::settings(&[(0x2, 0), (0x3, 128)]).write_to(&mut io)?;
        io.flush()?;
        Ok(Self {
            io,
            encoder: HpackEncoder::default(),
            decoder: HpackDecoder::default(),
            next_stream_id: 1,
            peer_max_frame_size: H2_DEFAULT_MAX_FRAME_SIZE,
            peer_conn_window: H2_DEFAULT_WINDOW_SIZE,
            goaway_last_stream: None,
            continuing_stream: None,
            streams: HashMap::new(),
        })
    }

    /// Opens a new odd-numbered HTTP/2 stream, transmits HPACK-compressed `HEADERS` and chunked
    /// `DATA` frames, and returns the assigned `stream_id` for concurrent multiplexing.
    pub fn start_request(
        &mut self,
        method: &str,
        scheme: &str,
        authority: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> io::Result<u32> {
        if self.goaway_last_stream.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "cannot open stream after peer GOAWAY",
            ));
        }
        let stream_id = self.next_stream_id;
        self.next_stream_id = self.next_stream_id.saturating_add(2);

        let mut hdrs: Vec<(&str, &str)> = Vec::with_capacity(4 + extra_headers.len());
        hdrs.push((":method", method));
        hdrs.push((":scheme", scheme));
        hdrs.push((":authority", authority));
        hdrs.push((":path", path));
        hdrs.extend_from_slice(extra_headers);

        let block = self.encoder.encode(&hdrs);
        let end_stream_on_headers = body.is_empty();
        H2Frame::headers(stream_id, block, end_stream_on_headers, true).write_to(&mut self.io)?;

        if !body.is_empty() {
            let chunk_cap = self.peer_max_frame_size.max(1);
            let mut offset = 0;
            while offset < body.len() {
                let end = (offset + chunk_cap).min(body.len());
                let is_last = end == body.len();
                let chunk = &body[offset..end];
                self.peer_conn_window -= chunk.len() as i64;
                H2Frame::data(stream_id, chunk.to_vec(), is_last).write_to(&mut self.io)?;
                offset = end;
            }
        }
        self.io.flush()?;
        self.streams.insert(stream_id, H2StreamBuffer::default());
        Ok(stream_id)
    }

    /// Reads and processes the next HTTP/2 frame from the peer (handling `SETTINGS`, `PING`,
    /// `WINDOW_UPDATE`, `HEADERS`+`CONTINUATION`, `DATA`, `RST_STREAM`, and `GOAWAY`).
    pub fn step(&mut self) -> io::Result<()> {
        let frame = H2Frame::read_from(&mut self.io)?;
        let sid = frame.header.stream_id;
        let flags = frame.header.flags;

        if let Some(expected_sid) = self.continuing_stream
            && (frame.header.frame_type != H2FrameType::Continuation || sid != expected_sid)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected HTTP/2 CONTINUATION frame for active header block",
            ));
        }

        match frame.header.frame_type {
            H2FrameType::Settings => {
                if (flags & H2FrameHeader::ACK) == 0 {
                    for chunk in frame.payload.as_chunks::<6>().0 {
                        let id = u16::from_be_bytes([chunk[0], chunk[1]]);
                        let val = u32::from_be_bytes([chunk[2], chunk[3], chunk[4], chunk[5]]);
                        if id == 0x5 && val >= 16_384 {
                            self.peer_max_frame_size = (val as usize).min(H2_HARD_MAX_FRAME_SIZE);
                        }
                    }
                    H2Frame::settings_ack().write_to(&mut self.io)?;
                    self.io.flush()?;
                }
            }
            H2FrameType::Ping => {
                if (flags & H2FrameHeader::ACK) == 0 && frame.payload.len() == 8 {
                    let mut opaque = [0_u8; 8];
                    opaque.copy_from_slice(&frame.payload);
                    H2Frame::ping(opaque, true).write_to(&mut self.io)?;
                    self.io.flush()?;
                }
            }
            H2FrameType::WindowUpdate => {
                if frame.payload.len() == 4 {
                    let inc = u32::from_be_bytes([
                        frame.payload[0],
                        frame.payload[1],
                        frame.payload[2],
                        frame.payload[3],
                    ]) & 0x7FFF_FFFF;
                    if sid == 0 {
                        self.peer_conn_window += i64::from(inc);
                    }
                }
            }
            H2FrameType::GoAway => {
                if frame.payload.len() >= 4 {
                    let last = u32::from_be_bytes([
                        frame.payload[0],
                        frame.payload[1],
                        frame.payload[2],
                        frame.payload[3],
                    ]) & 0x7FFF_FFFF;
                    self.goaway_last_stream = Some(last);
                }
            }
            H2FrameType::RstStream => {
                if frame.payload.len() == 4
                    && let Some(st) = self.streams.get_mut(&sid)
                {
                    let code = u32::from_be_bytes([
                        frame.payload[0],
                        frame.payload[1],
                        frame.payload[2],
                        frame.payload[3],
                    ]);
                    st.reset_error = Some(code);
                    st.end_stream = true;
                }
            }
            H2FrameType::Headers => {
                let mut slice = frame.payload.as_slice();
                let mut pad_len = 0_usize;
                if (flags & H2FrameHeader::PADDED) != 0 {
                    pad_len = usize::from(*slice.first().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "truncated padded HEADERS")
                    })?);
                    slice = &slice[1..];
                }
                if (flags & H2FrameHeader::PRIORITY) != 0 {
                    if slice.len() < 5 {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "truncated priority HEADERS",
                        ));
                    }
                    slice = &slice[5..];
                }
                if pad_len > slice.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "HEADERS padding exceeds payload",
                    ));
                }
                let frag = &slice[..slice.len() - pad_len];
                if let Some(st) = self.streams.get_mut(&sid) {
                    st.header_fragments.extend_from_slice(frag);
                    if (flags & H2FrameHeader::END_STREAM) != 0 {
                        st.end_stream = true;
                    }
                    if (flags & H2FrameHeader::END_HEADERS) != 0 {
                        let block = std::mem::take(&mut st.header_fragments);
                        let decoded = self.decoder.decode(&block)?;
                        for (k, v) in decoded {
                            if k == ":status" {
                                st.status = v.parse().unwrap_or(200);
                            } else {
                                st.headers.push((k, v));
                            }
                        }
                        st.headers_complete = true;
                    } else {
                        self.continuing_stream = Some(sid);
                    }
                }
            }
            H2FrameType::Continuation => {
                if let Some(st) = self.streams.get_mut(&sid) {
                    st.header_fragments.extend_from_slice(&frame.payload);
                    if (flags & H2FrameHeader::END_HEADERS) != 0 {
                        self.continuing_stream = None;
                        let block = std::mem::take(&mut st.header_fragments);
                        let decoded = self.decoder.decode(&block)?;
                        for (k, v) in decoded {
                            if k == ":status" {
                                st.status = v.parse().unwrap_or(200);
                            } else {
                                st.headers.push((k, v));
                            }
                        }
                        st.headers_complete = true;
                    }
                }
            }
            H2FrameType::Data => {
                let mut slice = frame.payload.as_slice();
                let mut pad_len = 0_usize;
                if (flags & H2FrameHeader::PADDED) != 0 {
                    pad_len = usize::from(*slice.first().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "truncated padded DATA")
                    })?);
                    slice = &slice[1..];
                }
                if pad_len > slice.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "DATA padding exceeds payload",
                    ));
                }
                let data = &slice[..slice.len() - pad_len];
                if let Some(st) = self.streams.get_mut(&sid) {
                    st.body.extend_from_slice(data);
                    if (flags & H2FrameHeader::END_STREAM) != 0 {
                        st.end_stream = true;
                    }
                }
                if !frame.payload.is_empty() {
                    let inc = frame.payload.len() as u32;
                    H2Frame::window_update(0, inc).write_to(&mut self.io)?;
                    if (flags & H2FrameHeader::END_STREAM) == 0 {
                        H2Frame::window_update(sid, inc).write_to(&mut self.io)?;
                    }
                    self.io.flush()?;
                }
            }
            H2FrameType::Priority | H2FrameType::PushPromise => {}
        }
        Ok(())
    }

    /// Pumps the HTTP/2 connection until all requested `stream_ids` finish and returns their
    /// decoded [`HttpResponse`]s (supporting arbitrary interleaved out-of-order completion).
    pub fn collect_responses(
        &mut self,
        stream_ids: &[u32],
    ) -> io::Result<HashMap<u32, HttpResponse>> {
        while stream_ids
            .iter()
            .any(|sid| self.streams.get(sid).is_some_and(|s| !s.end_stream))
        {
            self.step()?;
        }
        let mut out = HashMap::with_capacity(stream_ids.len());
        for &sid in stream_ids {
            let st = self.streams.remove(&sid).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("unknown H2 stream {sid}"))
            })?;
            if let Some(code) = st.reset_error {
                return Err(io::Error::new(
                    io::ErrorKind::ConnectionReset,
                    format!("HTTP/2 stream {sid} reset with error code {code}"),
                ));
            }
            out.insert(
                sid,
                HttpResponse {
                    status: st.status,
                    headers: st.headers,
                    body: st.body,
                },
            );
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn h2_frame_header_and_hpack_roundtrip() {
        let frame = H2Frame::settings(&[(0x3, 128), (0x4, 65_535)]);
        let raw = frame.to_bytes();
        let hdr = H2FrameHeader::decode(raw[..9].try_into().expect("9 bytes")).expect("decode");
        assert_eq!(hdr.frame_type, H2FrameType::Settings);
        assert_eq!(hdr.length, 12);
        assert_eq!(hdr.stream_id, 0);

        let block = hpack_encode_request("GET", "https", "api.iney.dev", "/v1/feed");
        assert_eq!(block[0], 0x82); // :method GET
        assert_eq!(block[1], 0x87); // :scheme https
        assert_eq!(block[2], 0x04); // :path literal
    }

    #[test]
    fn hpack_huffman_and_dynamic_table_match_rfc7541_vectors() {
        // RFC 7541 Appendix C.4 official Huffman test vectors!
        assert_eq!(
            hpack_huffman_encode(b"www.example.com"),
            vec![
                0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff
            ]
        );
        assert_eq!(
            hpack_huffman_decode(&[
                0xf1, 0xe3, 0xc2, 0xe5, 0xf2, 0x3a, 0x6b, 0xa0, 0xab, 0x90, 0xf4, 0xff
            ])
            .expect("decode www.example.com"),
            b"www.example.com"
        );
        assert_eq!(
            hpack_huffman_encode(b"no-cache"),
            vec![0xa8, 0xeb, 0x10, 0x64, 0x9c, 0xbf]
        );
        assert_eq!(
            hpack_huffman_decode(&[0x25, 0xa8, 0x49, 0xe9, 0x5b, 0xa9, 0x7d, 0x7f])
                .expect("decode custom-key"),
            b"custom-key"
        );

        let mut enc = HpackEncoder::default().with_huffman(true);
        let mut dec = HpackDecoder::default();
        let req1 = [
            (":method", "GET"),
            (":scheme", "https"),
            (":authority", "api.iney.dev"),
            (":path", "/v1/notes"),
            ("x-custom-token", "alpha-12345"),
            ("authorization", "Bearer secret"),
        ];
        let b1 = enc.encode(&req1);
        let d1 = dec.decode(&b1).expect("decode 1");
        assert_eq!(d1.len(), req1.len());
        assert_eq!(d1[4], ("x-custom-token".into(), "alpha-12345".into()));

        // Second request reuses dynamic table entry for `x-custom-token` (shorter encoded block!).
        let b2 = enc.encode(&req1);
        assert!(
            b2.len() < b1.len(),
            "dynamic table must compress repeated headers"
        );
        let d2 = dec.decode(&b2).expect("decode 2");
        assert_eq!(d2, d1);
    }

    #[test]
    fn h2_client_multiplexes_interleaved_streams_continuation_and_ping_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("addr");

        let server = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().expect("accept");
            let mut preface = [0_u8; 24];
            sock.read_exact(&mut preface).expect("preface");
            assert_eq!(&preface, H2_CLIENT_PREFACE);

            // Read client SETTINGS + 2 multiplexed HEADERS requests (stream 1 & stream 3).
            let f_settings = H2Frame::read_from(&mut sock).expect("client settings");
            assert_eq!(f_settings.header.frame_type, H2FrameType::Settings);
            let f_req1 = H2Frame::read_from(&mut sock).expect("req 1");
            let f_req3 = H2Frame::read_from(&mut sock).expect("req 3");
            assert_eq!(f_req1.header.stream_id, 1);
            assert_eq!(f_req3.header.stream_id, 3);

            // Server sends SETTINGS + PING + interleaved responses (stream 3 first, split HEADERS+CONTINUATION!).
            H2Frame::settings(&[(0x5, 16_384)])
                .write_to(&mut sock)
                .expect("srv settings");
            H2Frame::ping(*b"INEYPING", false)
                .write_to(&mut sock)
                .expect("srv ping");

            let mut srv_enc = HpackEncoder::default().with_huffman(true);
            let h3 = srv_enc.encode(&[(":status", "200"), ("x-stream", "three")]);
            let mid = h3.len() / 2;
            H2Frame::headers(3, h3[..mid].to_vec(), false, false)
                .write_to(&mut sock)
                .expect("h3 part1");
            H2Frame::continuation(3, h3[mid..].to_vec(), true)
                .write_to(&mut sock)
                .expect("h3 part2");

            let h1 = srv_enc.encode(&[(":status", "201"), ("x-stream", "one")]);
            H2Frame::headers(1, h1, false, true)
                .write_to(&mut sock)
                .expect("h1");

            // Interleave DATA chunks across stream 3 and stream 1.
            H2Frame::data(3, b"hello-".to_vec(), false)
                .write_to(&mut sock)
                .expect("d3a");
            H2Frame::data(1, b"first".to_vec(), true)
                .write_to(&mut sock)
                .expect("d1");
            H2Frame::data(3, b"three".to_vec(), true)
                .write_to(&mut sock)
                .expect("d3b");
            sock.flush().expect("flush");

            // Verify client sent back SETTINGS_ACK and PING_ACK (`PONG`) without closing early!
            let ack = H2Frame::read_from(&mut sock).expect("settings ack");
            assert_eq!(ack.header.frame_type, H2FrameType::Settings);
            assert_ne!(ack.header.flags & H2FrameHeader::ACK, 0);
            let pong = H2Frame::read_from(&mut sock).expect("pong");
            assert_eq!(pong.header.frame_type, H2FrameType::Ping);
            assert_ne!(pong.header.flags & H2FrameHeader::ACK, 0);
            assert_eq!(pong.payload, b"INEYPING");
            // Wait for client to close gracefully after reading all DATA chunks.
            let mut drain = [0_u8; 64];
            while sock.read(&mut drain).unwrap_or(0) > 0 {}
        });

        let stream = TcpStream::connect(addr).expect("connect");
        let mut client = H2Client::handshake(stream).expect("h2 handshake");
        let s1 = client
            .start_request("GET", "https", "localhost", "/one", &[], b"")
            .expect("start s1");
        let s3 = client
            .start_request("GET", "https", "localhost", "/three", &[], b"")
            .expect("start s3");
        assert_eq!((s1, s3), (1, 3));

        let responses = client.collect_responses(&[s1, s3]).expect("collect mux");
        drop(client);
        assert_eq!(responses[&1].status, 201);
        assert_eq!(responses[&1].body, b"first");
        assert_eq!(responses[&3].status, 200);
        assert_eq!(responses[&3].body, b"hello-three");
        server.join().expect("server join");
    }
}
