//! RFC 9113 HTTP/2 binary frame codec and compact HPACK static-table header encoding.

use std::io;

/// Official RFC 9113 HTTP/2 client connection preface.
pub const H2_CLIENT_PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";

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
    pub const END_HEADERS: u8 = 0x4;
    pub const ACK: u8 = 0x1;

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

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(9 + self.payload.len());
        out.extend_from_slice(&self.header.encode());
        out.extend_from_slice(&self.payload);
        out
    }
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
        // Static name index 4 (`:path`) without indexing
        out.push(0x04);
        hpack_string(&mut out, path.as_bytes());
    }
    // Static name index 1 (`:authority`) without indexing
    out.push(0x01);
    hpack_string(&mut out, authority.as_bytes());
    out
}

fn hpack_literal(out: &mut Vec<u8>, name: &str, value: &str) {
    out.push(0x00);
    hpack_string(out, name.as_bytes());
    hpack_string(out, value.as_bytes());
}

fn hpack_string(out: &mut Vec<u8>, bytes: &[u8]) {
    let mut len = bytes.len();
    if len < 127 {
        out.push(len as u8);
    } else {
        out.push(127);
        len -= 127;
        while len >= 128 {
            out.push(((len & 0x7F) | 0x80) as u8);
            len >>= 7;
        }
        out.push(len as u8);
    }
    out.extend_from_slice(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
