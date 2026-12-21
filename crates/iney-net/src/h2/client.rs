//! RFC 9113 HTTP/2 multiplexed stream client connection engine.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::num::NonZeroU32;

use crate::http::HttpResponse;

use super::frames::{
    H2_CLIENT_PREFACE, H2_DEFAULT_MAX_FRAME_SIZE, H2_DEFAULT_WINDOW_SIZE, H2_HARD_MAX_FRAME_SIZE,
    H2Frame, H2FrameHeader, H2FrameType,
};
use super::hpack::{HPACK_DEFAULT_TABLE_SIZE, HpackDecoder, HpackEncoder};

const H2_STREAM_HEADERS_COMPLETE: u8 = 1 << 0;
const H2_STREAM_END_STREAM: u8 = 1 << 1;
const H2_STREAM_HAS_RESET: u8 = 1 << 2;

#[derive(Debug, Default)]
struct H2StreamBuffer {
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// Error code valid iff `(flags & H2_STREAM_HAS_RESET) != 0` (preserves `0 = NO_ERROR` while
    /// avoiding `Option<u32>` 8-byte bloat -> `56 B` vs `64 B`).
    reset_error: u32,
    status: u16,
    flags: u8,
}

impl H2StreamBuffer {
    #[inline]
    const fn is_end_stream(&self) -> bool {
        (self.flags & H2_STREAM_END_STREAM) != 0
    }

    #[inline]
    fn set_end_stream(&mut self) {
        self.flags |= H2_STREAM_END_STREAM;
    }

    #[inline]
    fn set_headers_complete(&mut self) {
        self.flags |= H2_STREAM_HEADERS_COMPLETE;
    }

    #[inline]
    const fn reset_error(&self) -> Option<u32> {
        if (self.flags & H2_STREAM_HAS_RESET) != 0 {
            Some(self.reset_error)
        } else {
            None
        }
    }

    #[inline]
    fn set_reset_error(&mut self, code: u32) {
        self.reset_error = code;
        self.flags |= H2_STREAM_HAS_RESET;
    }
}

const _: () = {
    assert!(size_of::<H2StreamBuffer>() == 56);
    assert!(size_of::<Option<NonZeroU32>>() == 4);
};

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
    /// Last stream ID from peer `GOAWAY`, stored as `stream_id + 1` (RFC 9113 stream IDs are 31-bit
    /// `0..=0x7FFF_FFFF`, so `id + 1` never overflows and fits in `Option<NonZeroU32>` = `4 B`).
    goaway_last_stream: Option<NonZeroU32>,
    continuing_headers: Option<(u32, Vec<u8>)>,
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
            continuing_headers: None,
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
        if self.next_stream_id > 0x7FFF_FFFF {
            return Err(io::Error::other("HTTP/2 stream IDs exhausted"));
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
        let max_frame = self.peer_max_frame_size.max(1);
        if block.len() <= max_frame {
            H2Frame::headers(stream_id, block, end_stream_on_headers, true)
                .write_to(&mut self.io)?;
        } else {
            let mut chunks = block.chunks(max_frame).peekable();
            if let Some(first) = chunks.next() {
                H2Frame::headers(
                    stream_id,
                    first.to_vec(),
                    end_stream_on_headers,
                    chunks.peek().is_none(),
                )
                .write_to(&mut self.io)?;
            }
            while let Some(chunk) = chunks.next() {
                H2Frame::continuation(stream_id, chunk.to_vec(), chunks.peek().is_none())
                    .write_to(&mut self.io)?;
            }
        }

        if !body.is_empty() {
            let mut offset = 0;
            while offset < body.len() {
                let end = (offset + max_frame).min(body.len());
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

        if let Some((expected_sid, _)) = self.continuing_headers
            && (frame.header.frame_type != H2FrameType::Continuation || sid != expected_sid)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected HTTP/2 CONTINUATION frame for active header block",
            ));
        }

        match frame.header.frame_type {
            H2FrameType::Settings => self.handle_settings(sid, flags, &frame.payload)?,
            H2FrameType::Ping => self.handle_ping(sid, flags, &frame.payload)?,
            H2FrameType::WindowUpdate => self.handle_window_update(sid, &frame.payload)?,
            H2FrameType::GoAway => self.handle_goaway(sid, &frame.payload)?,
            H2FrameType::RstStream => self.handle_rst_stream(sid, &frame.payload)?,
            H2FrameType::Headers => self.handle_headers(sid, flags, &frame.payload)?,
            H2FrameType::Continuation => self.handle_continuation(sid, flags, &frame.payload)?,
            H2FrameType::Data => self.handle_data(sid, flags, &frame.payload)?,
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
            .any(|sid| self.streams.get(sid).is_some_and(|s| !s.is_end_stream()))
        {
            self.step()?;
        }
        let mut out = HashMap::with_capacity(stream_ids.len());
        for &sid in stream_ids {
            let st = self.streams.remove(&sid).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("unknown H2 stream {sid}"))
            })?;
            if let Some(code) = st.reset_error() {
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

    fn handle_settings(&mut self, sid: u32, flags: u8, payload: &[u8]) -> io::Result<()> {
        if sid != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 SETTINGS frame must use stream 0",
            ));
        }
        if (flags & H2FrameHeader::ACK) != 0 {
            if !payload.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "HTTP/2 SETTINGS ACK frame must have empty payload",
                ));
            }
            return Ok(());
        }
        if !payload.len().is_multiple_of(6) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 SETTINGS payload length must be a multiple of 6",
            ));
        }
        for chunk in payload.as_chunks::<6>().0 {
            let id = u16::from_be_bytes([chunk[0], chunk[1]]);
            let val = u32::from_be_bytes([chunk[2], chunk[3], chunk[4], chunk[5]]);
            match id {
                0x1 => {
                    // SETTINGS_HEADER_TABLE_SIZE
                    let capped = (val as usize).min(HPACK_DEFAULT_TABLE_SIZE);
                    self.encoder.set_max_table_size(capped);
                }
                0x5 if (16_384..=16_777_215).contains(&val) => {
                    // SETTINGS_MAX_FRAME_SIZE
                    self.peer_max_frame_size = (val as usize).min(H2_HARD_MAX_FRAME_SIZE);
                }
                _ => {}
            }
        }
        H2Frame::settings_ack().write_to(&mut self.io)?;
        self.io.flush()
    }

    fn handle_ping(&mut self, sid: u32, flags: u8, payload: &[u8]) -> io::Result<()> {
        if sid != 0 || payload.len() != 8 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid HTTP/2 PING frame",
            ));
        }
        if (flags & H2FrameHeader::ACK) == 0 {
            let mut opaque = [0_u8; 8];
            opaque.copy_from_slice(payload);
            H2Frame::ping(opaque, true).write_to(&mut self.io)?;
            self.io.flush()?;
        }
        Ok(())
    }

    fn handle_window_update(&mut self, sid: u32, payload: &[u8]) -> io::Result<()> {
        if payload.len() != 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid HTTP/2 WINDOW_UPDATE payload length",
            ));
        }
        let inc =
            u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) & 0x7FFF_FFFF;
        if inc == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 WINDOW_UPDATE increment must be non-zero",
            ));
        }
        if sid == 0 {
            self.peer_conn_window += i64::from(inc);
        }
        Ok(())
    }

    fn handle_goaway(&mut self, sid: u32, payload: &[u8]) -> io::Result<()> {
        if sid != 0 || payload.len() < 8 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid HTTP/2 GOAWAY frame",
            ));
        }
        let last =
            u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) & 0x7FFF_FFFF;
        let error_code = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
        let encoded_last = NonZeroU32::new(last + 1).expect("31-bit stream id + 1 is non-zero");
        self.goaway_last_stream = Some(
            self.goaway_last_stream
                .map_or(encoded_last, |prev| prev.min(encoded_last)),
        );
        for (&open_sid, st) in &mut self.streams {
            if open_sid > last && !st.is_end_stream() {
                st.set_reset_error(error_code);
                st.set_end_stream();
            }
        }
        Ok(())
    }

    fn handle_rst_stream(&mut self, sid: u32, payload: &[u8]) -> io::Result<()> {
        if sid == 0 || payload.len() != 4 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid HTTP/2 RST_STREAM frame",
            ));
        }
        if let Some(st) = self.streams.get_mut(&sid) {
            let code = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
            st.set_reset_error(code);
            st.set_end_stream();
        }
        Ok(())
    }

    fn handle_headers(&mut self, sid: u32, flags: u8, payload: &[u8]) -> io::Result<()> {
        if sid == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 HEADERS frame must not use stream 0",
            ));
        }
        let mut slice = payload;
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
        if (flags & H2FrameHeader::END_STREAM) != 0
            && let Some(st) = self.streams.get_mut(&sid)
        {
            st.set_end_stream();
        }
        if (flags & H2FrameHeader::END_HEADERS) != 0 {
            self.decode_and_apply_headers(sid, frag)?;
        } else {
            self.continuing_headers = Some((sid, frag.to_vec()));
        }
        Ok(())
    }

    fn handle_continuation(&mut self, sid: u32, flags: u8, payload: &[u8]) -> io::Result<()> {
        if sid == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 CONTINUATION frame must not use stream 0",
            ));
        }
        let Some((expected_sid, mut block)) = self.continuing_headers.take() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unexpected HTTP/2 CONTINUATION frame without active header block",
            ));
        };
        if sid != expected_sid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 CONTINUATION stream ID mismatch",
            ));
        }
        if block.len().saturating_add(payload.len()) > H2_HARD_MAX_FRAME_SIZE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 header block exceeds hard safety limit",
            ));
        }
        block.extend_from_slice(payload);
        if (flags & H2FrameHeader::END_HEADERS) != 0 {
            self.decode_and_apply_headers(sid, &block)?;
        } else {
            self.continuing_headers = Some((sid, block));
        }
        Ok(())
    }

    fn decode_and_apply_headers(&mut self, sid: u32, block: &[u8]) -> io::Result<()> {
        // Always decode HPACK blocks even for unknown/closed streams so the dynamic table stays synced.
        let decoded = self.decoder.decode(block)?;
        if let Some(st) = self.streams.get_mut(&sid) {
            for (k, v) in decoded {
                if k == ":status" {
                    let code = v.parse::<u16>().map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("invalid HTTP/2 :status value `{v}`"),
                        )
                    })?;
                    st.status = code;
                } else {
                    st.headers.push((k, v));
                }
            }
            st.set_headers_complete();
        }
        Ok(())
    }

    fn handle_data(&mut self, sid: u32, flags: u8, payload: &[u8]) -> io::Result<()> {
        if sid == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "HTTP/2 DATA frame must not use stream 0",
            ));
        }
        let mut slice = payload;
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
                st.set_end_stream();
            }
        }
        if !payload.is_empty() {
            let inc = payload.len() as u32;
            H2Frame::window_update(0, inc).write_to(&mut self.io)?;
            if (flags & H2FrameHeader::END_STREAM) == 0 {
                H2Frame::window_update(sid, inc).write_to(&mut self.io)?;
            }
            self.io.flush()?;
        }
        Ok(())
    }
}
