//! RFC 9113 HTTP/2 binary frame types, headers, and serialization.

use std::io::{self, Read, Write};

/// Official RFC 9113 HTTP/2 client connection preface.
pub const H2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

/// Default RFC 9113 initial flow-control window size (65,535 bytes).
pub const H2_DEFAULT_WINDOW_SIZE: i64 = 65_535;
/// Default RFC 9113 maximum frame payload size (16,384 bytes).
pub const H2_DEFAULT_MAX_FRAME_SIZE: usize = 16_384;
/// Upper safety cap on a single inbound HTTP/2 frame payload (1 MiB).
pub(super) const H2_HARD_MAX_FRAME_SIZE: usize = 1024 * 1024;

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
