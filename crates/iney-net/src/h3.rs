//! RFC 9000 / RFC 9114 HTTP/3 (QUIC) variable-length integer codec, full frame codec,
//! RFC 9204 QPACK header compression, and multiplexed bidirectional HTTP/3 stream engine.

use std::collections::HashMap;
use std::io;
use std::num::NonZeroU64;
use std::time::Duration;

use crate::http::HttpResponse;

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

/// Decoded RFC 9114 HTTP/3 frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum H3Frame {
    Data(Vec<u8>),
    Headers(Vec<u8>),
    CancelPush(u64),
    Settings(Vec<(u64, u64)>),
    GoAway(u64),
    MaxPushId(u64),
    Unknown { frame_type: u64, payload: Vec<u8> },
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

impl H3Frame {
    /// Serializes this HTTP/3 frame to wire bytes.
    pub fn encode(&self) -> io::Result<Vec<u8>> {
        match self {
            Self::Data(b) => encode_h3_frame(H3FrameType::Data, b),
            Self::Headers(b) => encode_h3_frame(H3FrameType::Headers, b),
            Self::CancelPush(id) => {
                let mut payload = Vec::with_capacity(8);
                encode_quic_varint(*id, &mut payload)?;
                encode_h3_frame(H3FrameType::CancelPush, &payload)
            }
            Self::Settings(pairs) => {
                let mut payload = Vec::with_capacity(pairs.len() * 8);
                for &(k, v) in pairs {
                    encode_quic_varint(k, &mut payload)?;
                    encode_quic_varint(v, &mut payload)?;
                }
                encode_h3_frame(H3FrameType::Settings, &payload)
            }
            Self::GoAway(id) => {
                let mut payload = Vec::with_capacity(8);
                encode_quic_varint(*id, &mut payload)?;
                encode_h3_frame(H3FrameType::GoAway, &payload)
            }
            Self::MaxPushId(id) => {
                let mut payload = Vec::with_capacity(8);
                encode_quic_varint(*id, &mut payload)?;
                encode_h3_frame(H3FrameType::MaxPushId, &payload)
            }
            Self::Unknown {
                frame_type,
                payload,
            } => {
                let mut out = Vec::with_capacity(16 + payload.len());
                encode_quic_varint(*frame_type, &mut out)?;
                encode_quic_varint(payload.len() as u64, &mut out)?;
                out.extend_from_slice(payload);
                Ok(out)
            }
        }
    }

    /// Decodes a single HTTP/3 frame from `buf`, returning `(frame, bytes_consumed)`.
    pub fn decode(buf: &[u8]) -> io::Result<(Self, usize)> {
        let (ftype, o1) = decode_quic_varint(buf)?;
        let (flen, o2) = decode_quic_varint(&buf[o1..])?;
        let flen_usize = usize::try_from(flen)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "H3 frame length overflow"))?;
        let body_start = o1 + o2;
        let total = body_start
            .checked_add(flen_usize)
            .filter(|&end| end <= buf.len())
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated H3 frame"))?;
        let payload = &buf[body_start..total];
        let frame = match ftype {
            0x00 => Self::Data(payload.to_vec()),
            0x01 => Self::Headers(payload.to_vec()),
            0x03 => Self::CancelPush(decode_quic_varint(payload)?.0),
            0x04 => {
                let mut pos = 0;
                let mut pairs = Vec::new();
                while pos < payload.len() {
                    let (k, c1) = decode_quic_varint(&payload[pos..])?;
                    pos += c1;
                    let (v, c2) = decode_quic_varint(&payload[pos..])?;
                    pos += c2;
                    pairs.push((k, v));
                }
                Self::Settings(pairs)
            }
            0x07 => Self::GoAway(decode_quic_varint(payload)?.0),
            0x0D => Self::MaxPushId(decode_quic_varint(payload)?.0),
            other => Self::Unknown {
                frame_type: other,
                payload: payload.to_vec(),
            },
        };
        Ok((frame, total))
    }
}

// =========================================================================
// RFC 9204 QPACK Static-Table Header Compression (0-dynamic-table mode)
// =========================================================================

/// Key RFC 9204 Appendix A QPACK static table entries `(static_index, name, value)`.
const QPACK_STATIC: &[(usize, &str, &str)] = &[
    (0, ":authority", ""),
    (1, ":path", "/"),
    (15, ":method", "CONNECT"),
    (16, ":method", "DELETE"),
    (17, ":method", "GET"),
    (18, ":method", "HEAD"),
    (19, ":method", "OPTIONS"),
    (20, ":method", "POST"),
    (21, ":method", "PUT"),
    (22, ":scheme", "http"),
    (23, ":scheme", "https"),
    (24, ":status", "103"),
    (25, ":status", "200"),
    (26, ":status", "304"),
    (27, ":status", "404"),
    (28, ":status", "503"),
    (29, "accept", "*/*"),
    (31, "accept-encoding", "gzip, deflate, br"),
    (44, "content-type", "application/json"),
    (46, "content-type", "application/octet-stream"),
    (52, "content-type", "text/html; charset=utf-8"),
    (53, "content-type", "text/plain"),
    (63, ":status", "100"),
    (64, ":status", "204"),
    (65, ":status", "206"),
    (66, ":status", "302"),
    (67, ":status", "400"),
    (68, ":status", "403"),
    (71, ":status", "500"),
    (84, "authorization", ""),
    (95, "user-agent", ""),
];

fn qpack_encode_int(out: &mut Vec<u8>, prefix_bits: u8, mask: u8, value: usize) {
    let max_p = (1_usize << prefix_bits) - 1;
    if value < max_p {
        out.push(mask | (value as u8));
    } else {
        out.push(mask | (max_p as u8));
        let mut rem = value - max_p;
        while rem >= 128 {
            out.push(((rem & 0x7F) | 0x80) as u8);
            rem >>= 7;
        }
        out.push(rem as u8);
    }
}

fn qpack_decode_int(buf: &[u8], prefix_bits: u8) -> io::Result<(usize, usize)> {
    let first = *buf
        .first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "empty QPACK int"))?;
    let max_p = (1_usize << prefix_bits) - 1;
    let val = usize::from(first) & max_p;
    if val < max_p {
        return Ok((val, 1));
    }
    let mut res = max_p;
    let mut shift = 0_u32;
    let mut pos = 1_usize;
    loop {
        let b = *buf
            .get(pos)
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated QPACK int"))?;
        pos += 1;
        if shift >= 28 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "QPACK int overflow",
            ));
        }
        res += usize::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok((res, pos));
        }
        shift += 7;
    }
}

/// Encodes HTTP/3 headers using RFC 9204 QPACK static-table & literal representations
/// (Required Insert Count = 0, Delta Base = 0 -> zero head-of-line blocking across QUIC streams!).
#[must_use]
pub fn qpack_encode_headers(headers: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + headers.len() * 16);
    // Encoded Field Section Prefix (RFC 9204 §4.5.1): Required Insert Count=0, S=0, Delta Base=0.
    out.push(0x00);
    out.push(0x00);

    for &(name, value) in headers {
        if let Some(&(idx, _, _)) = QPACK_STATIC
            .iter()
            .find(|&&(_, k, v)| k == name && v == value)
        {
            // Indexed Field Line (static: `11xxxxxx`, 6-bit prefix).
            qpack_encode_int(&mut out, 6, 0xC0, idx);
        } else if let Some(&(idx, _, _)) = QPACK_STATIC.iter().find(|&&(_, k, _)| k == name) {
            // Literal Field Line With Name Reference (static: `0101xxxx`, 4-bit prefix).
            qpack_encode_int(&mut out, 4, 0x50, idx);
            qpack_encode_int(&mut out, 7, 0x00, value.len());
            out.extend_from_slice(value.as_bytes());
        } else {
            // Literal Field Line With Literal Name (`0010xxxx`, 3-bit name len prefix).
            qpack_encode_int(&mut out, 3, 0x20, name.len());
            out.extend_from_slice(name.as_bytes());
            qpack_encode_int(&mut out, 7, 0x00, value.len());
            out.extend_from_slice(value.as_bytes());
        }
    }
    out
}

/// Decodes an RFC 9204 QPACK header block (Required Insert Count = 0) into `(name, value)` pairs.
pub fn qpack_decode_headers(block: &[u8]) -> io::Result<Vec<(String, String)>> {
    if block.len() < 2 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "truncated QPACK header prefix",
        ));
    }
    let (ric, c1) = qpack_decode_int(block, 8)?;
    if ric != 0 {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "QPACK dynamic table required insert count > 0 is unsupported in 0-HOL mode",
        ));
    }
    let (_db, c2) = qpack_decode_int(&block[c1..], 7)?;
    let mut pos = c1 + c2;
    let mut out = Vec::new();

    while pos < block.len() {
        let b = block[pos];
        if (b & 0xC0) == 0xC0 {
            // Static Indexed Field Line (`11xxxxxx`).
            let (idx, used) = qpack_decode_int(&block[pos..], 6)?;
            pos += used;
            let &(_, k, v) = QPACK_STATIC
                .iter()
                .find(|&&(i, _, _)| i == idx)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unknown QPACK static index {idx}"),
                    )
                })?;
            out.push((k.to_owned(), v.to_owned()));
        } else if (b & 0xD0) == 0x50 {
            // Literal With Static Name Reference (`01x1xxxx`).
            let (idx, used) = qpack_decode_int(&block[pos..], 4)?;
            pos += used;
            let &(_, k, _) = QPACK_STATIC
                .iter()
                .find(|&&(i, _, _)| i == idx)
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unknown QPACK static name index {idx}"),
                    )
                })?;
            let val = decode_qpack_string(block, &mut pos, 7)?;
            out.push((k.to_owned(), val));
        } else if (b & 0xE0) == 0x20 {
            // Literal With Literal Name (`001xxxxx`, H bit at bit 3, 3-bit len prefix).
            let name = decode_qpack_string(block, &mut pos, 3)?;
            let val = decode_qpack_string(block, &mut pos, 7)?;
            out.push((name, val));
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unsupported QPACK field line prefix {b:#x}"),
            ));
        }
    }
    Ok(out)
}

fn decode_qpack_string(block: &[u8], pos: &mut usize, prefix_bits: u8) -> io::Result<String> {
    let first = *block
        .get(*pos)
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated QPACK string"))?;
    let huffman_mask = 1_u8 << prefix_bits;
    let is_huffman = (first & huffman_mask) != 0;
    let (len, used) = qpack_decode_int(&block[*pos..], prefix_bits)?;
    *pos += used;
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= block.len())
        .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "truncated QPACK value"))?;
    let raw = &block[*pos..end];
    *pos = end;
    let bytes = if is_huffman {
        crate::h2::hpack_huffman_decode(raw)?
    } else {
        raw.to_vec()
    };
    String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "non-UTF-8 QPACK string"))
}

// =========================================================================
// RFC 9114 HTTP/3 Multiplexed QUIC Stream State Machine
// =========================================================================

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

#[derive(Debug, Default)]
struct H3StreamState {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    rx_buf: Vec<u8>,
    finished: bool,
}

/// RFC 9114 HTTP/3 multiplexed connection state machine managing control stream (`SETTINGS` /
/// `GOAWAY`) and independent client-initiated bidirectional QUIC streams (`0, 4, 8, ...`).
#[derive(Debug)]
pub struct H3Connection {
    config: Http3Config,
    next_bidi_stream_id: u64,
    /// Last stream ID from peer `GOAWAY`, stored as `stream_id + 1` (RFC 9000 QUIC varints are
    /// 62-bit `< 2^62`, so `id + 1` never overflows and fits in `Option<NonZeroU64>` = `8 B`).
    goaway_stream_id: Option<NonZeroU64>,
    streams: HashMap<u64, H3StreamState>,
}

const _: () = {
    assert!(size_of::<Option<NonZeroU64>>() == 8);
};

impl H3Connection {
    #[must_use]
    pub fn new(config: Http3Config) -> Self {
        Self {
            config,
            next_bidi_stream_id: 0,
            goaway_stream_id: None,
            streams: HashMap::new(),
        }
    }

    /// Produces the initial unidirectional HTTP/3 control stream bytes (`stream_type = 0x00` + `SETTINGS`).
    pub fn encode_control_stream_init(&self) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        encode_quic_varint(0x00, &mut out)?; // Control stream type
        // QPACK_MAX_TABLE_CAPACITY(1)=0, QPACK_BLOCKED_STREAMS(7)=0 (0-HOL blocking)
        let settings = H3Frame::Settings(vec![(0x01, 0), (0x07, 0)]).encode()?;
        out.extend_from_slice(&settings);
        Ok(out)
    }

    /// Processes inbound HTTP/3 control-stream bytes (`SETTINGS` / `GOAWAY`).
    pub fn recv_control_frames(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut pos = 0;
        while pos < bytes.len() {
            let (frame, used) = H3Frame::decode(&bytes[pos..])?;
            pos += used;
            if let H3Frame::GoAway(id) = frame {
                self.goaway_stream_id =
                    NonZeroU64::new(id.saturating_add(1)).or(Some(NonZeroU64::MAX));
            }
        }
        Ok(())
    }

    /// Allocates the next client-initiated bidirectional QUIC stream (`0, 4, 8, ...`) and returns
    /// `(stream_id, encoded_h3_frames)` ready for QUIC stream transmission.
    pub fn open_request_stream(
        &mut self,
        method: &str,
        scheme: &str,
        authority: &str,
        path: &str,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> io::Result<(u64, Vec<u8>)> {
        if self.goaway_stream_id.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "HTTP/3 peer sent GOAWAY",
            ));
        }
        if self.streams.len() >= self.config.max_concurrent_bidi_streams as usize {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "HTTP/3 max_concurrent_bidi_streams budget reached",
            ));
        }
        let stream_id = self.next_bidi_stream_id;
        self.next_bidi_stream_id += 4;

        let mut hdrs = Vec::with_capacity(4 + extra_headers.len());
        hdrs.push((":method", method));
        hdrs.push((":scheme", scheme));
        hdrs.push((":authority", authority));
        hdrs.push((":path", path));
        hdrs.extend_from_slice(extra_headers);

        let mut wire = H3Frame::Headers(qpack_encode_headers(&hdrs)).encode()?;
        if !body.is_empty() {
            wire.extend_from_slice(&H3Frame::Data(body.to_vec()).encode()?);
        }
        self.streams.insert(stream_id, H3StreamState::default());
        Ok((stream_id, wire))
    }

    /// Feeds inbound QUIC stream bytes for `stream_id` (zero head-of-line blocking between streams!).
    pub fn recv_stream_data(&mut self, stream_id: u64, bytes: &[u8], fin: bool) -> io::Result<()> {
        let st = self.streams.get_mut(&stream_id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("unknown H3 stream {stream_id}"),
            )
        })?;
        st.rx_buf.extend_from_slice(bytes);
        let mut consumed = 0;
        while consumed < st.rx_buf.len() {
            match H3Frame::decode(&st.rx_buf[consumed..]) {
                Ok((frame, used)) => {
                    consumed += used;
                    match frame {
                        H3Frame::Headers(block) => {
                            for (k, v) in qpack_decode_headers(&block)? {
                                if k == ":status" {
                                    st.status = v.parse().unwrap_or(200);
                                } else {
                                    st.headers.push((k, v));
                                }
                            }
                        }
                        H3Frame::Data(chunk) => st.body.extend_from_slice(&chunk),
                        _ => {}
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
                Err(e) => return Err(e),
            }
        }
        if consumed > 0 {
            st.rx_buf.drain(..consumed);
        }
        if fin {
            st.finished = true;
        }
        Ok(())
    }

    /// Takes the completed [`HttpResponse`] for `stream_id` once FIN has arrived.
    pub fn take_response(&mut self, stream_id: u64) -> Option<HttpResponse> {
        if self.streams.get(&stream_id).is_some_and(|s| s.finished) {
            let st = self.streams.remove(&stream_id)?;
            Some(HttpResponse {
                status: st.status,
                headers: st.headers,
                body: st.body,
            })
        } else {
            None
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
        let (decoded, used) = H3Frame::decode(&frame).expect("decode h3 frame");
        assert_eq!(used, frame.len());
        assert_eq!(decoded, H3Frame::Data(b"hello h3".to_vec()));
    }

    #[test]
    fn h3_connection_qpack_and_independent_bidi_streams_have_zero_hol_blocking() {
        let mut h3 = H3Connection::new(Http3Config {
            max_concurrent_bidi_streams: 2,
            ..Http3Config::default()
        });
        let init = h3.encode_control_stream_init().expect("control init");
        assert_eq!(init[0], 0x00);

        let (s0, req0_wire) = h3
            .open_request_stream(
                "GET",
                "https",
                "api.iney.dev",
                "/a",
                &[("x-req", "zero")],
                b"",
            )
            .expect("open s0");
        let (s4, _) = h3
            .open_request_stream("POST", "https", "api.iney.dev", "/b", &[], b"payload")
            .expect("open s4");
        assert_eq!((s0, s4), (0, 4));
        // Enforces max_concurrent_bidi_streams budget cleanly.
        assert!(
            h3.open_request_stream("GET", "https", "api.iney.dev", "/c", &[], b"")
                .is_err()
        );

        // Verify QPACK request roundtrip on wire bytes of stream 0!
        let (H3Frame::Headers(req0_qpack), _) = H3Frame::decode(&req0_wire).expect("decode req0")
        else {
            panic!("expected HEADERS frame");
        };
        let req0_hdrs = qpack_decode_headers(&req0_qpack).expect("qpack decode req0");
        assert!(req0_hdrs.contains(&(":method".into(), "GET".into())));
        assert!(req0_hdrs.contains(&("x-req".into(), "zero".into())));

        // Stream 4 completes BEFORE stream 0 (independent QUIC stream delivery, 0 HOL blocking!).
        let mut resp4 = H3Frame::Headers(qpack_encode_headers(&[
            (":status", "200"),
            ("content-type", "application/json"),
        ]))
        .encode()
        .expect("r4 hdr");
        resp4.extend_from_slice(
            &H3Frame::Data(br#"{"ok":true}"#.to_vec())
                .encode()
                .expect("r4 body"),
        );
        // Feed in split chunks to test incremental reassembly.
        h3.recv_stream_data(s4, &resp4[..5], false)
            .expect("r4 part1");
        assert!(h3.take_response(s4).is_none());
        h3.recv_stream_data(s4, &resp4[5..], true)
            .expect("r4 part2");
        let r4 = h3.take_response(s4).expect("s4 completed");
        assert_eq!(r4.status, 200);
        assert_eq!(r4.body, br#"{"ok":true}"#);

        // GOAWAY blocks opening subsequent streams cleanly.
        let goaway = H3Frame::GoAway(4).encode().expect("goaway");
        h3.recv_control_frames(&goaway).expect("recv goaway");
        assert!(
            h3.open_request_stream("GET", "https", "api.iney.dev", "/after", &[], b"")
                .is_err()
        );
    }
}
