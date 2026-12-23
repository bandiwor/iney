//! RFC 6455 WebSocket client (`ws://` and `wss://` over TLS 1.3) with zero extra dependencies
//! (includes compact pure-Rust SHA-1 + Base64 for `Sec-WebSocket-Accept` verification).

use std::io::{self, BufReader, Read, Write};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::http::read_line_bounded;
use crate::tls::NetStream;
use crate::url::Url;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Default maximum incoming WebSocket frame payload size (16 MiB).
pub const DEFAULT_MAX_WS_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_WS_HANDSHAKE_LINE_BYTES: usize = 8 * 1024;
const MAX_WS_HANDSHAKE_HEADERS: usize = 128;

/// Decoded WebSocket message frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsMessage {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

/// Connected RFC 6455 WebSocket client stream.
#[derive(Debug)]
pub struct WebSocketClient {
    reader: BufReader<NetStream>,
    mask_seed: u64,
    max_frame_bytes: usize,
}

impl WebSocketClient {
    /// Connects to a `ws://` or `wss://` endpoint and validates the RFC 6455 upgrade handshake.
    pub fn connect(url_str: &str, timeout: Duration) -> io::Result<Self> {
        let url = Url::parse(url_str)?;
        let mut stream = NetStream::connect(&url, timeout, &[b"http/1.1"])?;

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0x1234_5678, |d| d.as_nanos() as u64);
        let mut key_raw = [0_u8; 16];
        for (i, b) in key_raw.iter_mut().enumerate() {
            *b = ((nanos.rotate_left((i as u32) * 5)) ^ ((i as u64).wrapping_mul(0x9E37_79B9)))
                as u8;
        }
        let ws_key = base64_encode(&key_raw);
        let expected_accept = compute_accept_key(&ws_key);

        let upgrade = format!(
            "GET {} HTTP/1.1\r\n\
             Host: {}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {}\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n",
            url.path_and_query,
            url.host_header(),
            ws_key
        );
        stream.write_all(upgrade.as_bytes())?;
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let Some(status) = read_line_bounded(&mut reader, MAX_WS_HANDSHAKE_LINE_BYTES)? else {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before WebSocket handshake status line",
            ));
        };
        if !status.contains("101") {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionRefused,
                format!("WebSocket upgrade failed: {}", status.trim()),
            ));
        }

        let mut accept_ok = false;
        let mut header_count = 0_usize;
        while let Some(line) = read_line_bounded(&mut reader, MAX_WS_HANDSHAKE_LINE_BYTES)? {
            if line == "\r\n" || line == "\n" {
                break;
            }
            header_count += 1;
            if header_count > MAX_WS_HANDSHAKE_HEADERS {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WebSocket handshake exceeded header count limit",
                ));
            }
            if let Some((k, v)) = line.split_once(':')
                && k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                && v.trim() == expected_accept
            {
                accept_ok = true;
            }
        }

        if !accept_ok {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid Sec-WebSocket-Accept header",
            ));
        }

        Ok(Self {
            reader,
            mask_seed: nanos ^ 0xA5A5_5A5A_1357_9BDF,
            max_frame_bytes: DEFAULT_MAX_WS_FRAME_BYTES,
        })
    }

    /// Configures the maximum accepted incoming WebSocket frame payload size in bytes.
    pub const fn with_max_frame_bytes(mut self, limit: usize) -> Self {
        self.max_frame_bytes = limit;
        self
    }

    /// Updates the maximum accepted incoming WebSocket frame payload size in bytes.
    pub fn set_max_frame_bytes(&mut self, limit: usize) {
        self.max_frame_bytes = limit;
    }

    /// Returns the currently configured maximum incoming frame payload size in bytes.
    pub const fn max_frame_bytes(&self) -> usize {
        self.max_frame_bytes
    }

    /// Sends a masked RFC 6455 WebSocket frame.
    pub fn send(&mut self, msg: &WsMessage) -> io::Result<()> {
        let (opcode, payload): (u8, &[u8]) = match msg {
            WsMessage::Text(s) => (0x1, s.as_bytes()),
            WsMessage::Binary(b) => (0x2, b),
            WsMessage::Close => (0x8, &[]),
            WsMessage::Ping(b) => (0x9, b),
            WsMessage::Pong(b) => (0xA, b),
        };
        let mask = self.next_mask();
        let mut frame = Vec::with_capacity(14 + payload.len());
        frame.push(0x80 | opcode); // FIN=1
        let len = payload.len();
        if len < 126 {
            frame.push(0x80 | (len as u8));
        } else if let Ok(len16) = u16::try_from(len) {
            frame.push(0x80 | 0x7E);
            frame.extend_from_slice(&len16.to_be_bytes());
        } else {
            frame.push(0x80 | 0x7F);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        let payload_start = frame.len();
        frame.extend_from_slice(payload);
        apply_ws_mask(&mut frame[payload_start..], mask);
        let writer = self.reader.get_mut();
        writer.write_all(&frame)?;
        writer.flush()
    }

    /// Reads the next RFC 6455 WebSocket message frame, enforcing [`Self::max_frame_bytes`].
    pub fn recv(&mut self) -> io::Result<WsMessage> {
        read_ws_frame(&mut self.reader, self.max_frame_bytes)
    }

    fn next_mask(&mut self) -> [u8; 4] {
        // SplitMix64 step for fast non-zero masking keys.
        self.mask_seed = self.mask_seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.mask_seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z as u32).to_be_bytes()
    }
}

pub(crate) fn read_ws_frame<R: Read>(
    reader: &mut R,
    max_frame_bytes: usize,
) -> io::Result<WsMessage> {
    let mut hdr = [0_u8; 2];
    reader.read_exact(&mut hdr)?;
    let opcode = hdr[0] & 0x0F;
    let masked = (hdr[1] & 0x80) != 0;
    let mut len = u64::from(hdr[1] & 0x7F);
    if len == 126 {
        let mut ext = [0_u8; 2];
        reader.read_exact(&mut ext)?;
        len = u64::from(u16::from_be_bytes(ext));
    } else if len == 127 {
        let mut ext = [0_u8; 8];
        reader.read_exact(&mut ext)?;
        len = u64::from_be_bytes(ext);
        if (len & (1_u64 << 63)) != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid RFC 6455 64-bit WebSocket length (MSB set)",
            ));
        }
    }
    if opcode >= 0x8 && len > 125 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "WebSocket control frame payload exceeds 125 bytes",
        ));
    }
    let payload_len = usize::try_from(len).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "WebSocket frame length overflows usize",
        )
    })?;
    if payload_len > max_frame_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "WebSocket frame payload ({payload_len} bytes) exceeds limit ({max_frame_bytes} bytes)"
            ),
        ));
    }
    let mask = if masked {
        let mut m = [0_u8; 4];
        reader.read_exact(&mut m)?;
        Some(m)
    } else {
        None
    };
    let mut payload = vec![0_u8; payload_len];
    reader.read_exact(&mut payload)?;
    if let Some(m) = mask {
        apply_ws_mask(&mut payload, m);
    }
    match opcode {
        0x1 => String::from_utf8(payload)
            .map(WsMessage::Text)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        0x2 => Ok(WsMessage::Binary(payload)),
        0x8 => Ok(WsMessage::Close),
        0x9 => Ok(WsMessage::Ping(payload)),
        0xA => Ok(WsMessage::Pong(payload)),
        other => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("unsupported WebSocket opcode: {other:#x}"),
        )),
    }
}

/// Applies RFC 6455 4-byte cyclic XOR mask using 8-byte word chunks.
#[inline]
fn apply_ws_mask(buf: &mut [u8], mask: [u8; 4]) {
    let mask64 = u64::from_ne_bytes([
        mask[0], mask[1], mask[2], mask[3], mask[0], mask[1], mask[2], mask[3],
    ]);
    let (chunks, tail) = buf.as_chunks_mut::<8>();
    for chunk in chunks {
        *chunk = (u64::from_ne_bytes(*chunk) ^ mask64).to_ne_bytes();
    }
    for (i, b) in tail.iter_mut().enumerate() {
        *b ^= mask[i & 3];
    }
}

/// Computes the RFC 6455 `Sec-WebSocket-Accept` header value (`Base64(SHA1(key + GUID))`).
pub fn compute_accept_key(client_key: &str) -> String {
    let mut input = Vec::with_capacity(client_key.len() + WS_GUID.len());
    input.extend_from_slice(client_key.as_bytes());
    input.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1(&input))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h0 = 0x6745_2301_u32;
    let mut h1 = 0xEFCD_AB89_u32;
    let mut h2 = 0x98BA_DCFE_u32;
    let mut h3 = 0x1032_5476_u32;
    let mut h4 = 0xC3D2_E1F0_u32;

    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut sched = [0_u32; 80];
        for (idx, bytes) in chunk.as_chunks::<4>().0.iter().enumerate() {
            sched[idx] = u32::from_be_bytes(*bytes);
        }
        for idx in 16..80 {
            sched[idx] = (sched[idx - 3] ^ sched[idx - 8] ^ sched[idx - 14] ^ sched[idx - 16])
                .rotate_left(1);
        }
        let (mut st0, mut st1, mut st2, mut st3, mut st4) = (h0, h1, h2, h3, h4);
        for (idx, &word) in sched.iter().enumerate() {
            let (mix, round_k) = match idx {
                0..=19 => ((st1 & st2) | ((!st1) & st3), 0x5A82_7999_u32),
                20..=39 => (st1 ^ st2 ^ st3, 0x6ED9_EBA1_u32),
                40..=59 => ((st1 & st2) | (st1 & st3) | (st2 & st3), 0x8F1B_BCDC_u32),
                _ => (st1 ^ st2 ^ st3, 0xCA62_C1D6_u32),
            };
            let temp = st0
                .rotate_left(5)
                .wrapping_add(mix)
                .wrapping_add(st4)
                .wrapping_add(round_k)
                .wrapping_add(word);
            st4 = st3;
            st3 = st2;
            st2 = st1.rotate_left(30);
            st1 = st0;
            st0 = temp;
        }
        h0 = h0.wrapping_add(st0);
        h1 = h1.wrapping_add(st1);
        h2 = h2.wrapping_add(st2);
        h3 = h3.wrapping_add(st3);
        h4 = h4.wrapping_add(st4);
    }

    let mut digest = [0_u8; 20];
    for (i, h) in [h0, h1, h2, h3, h4].into_iter().enumerate() {
        digest[i * 4..i * 4 + 4].copy_from_slice(&h.to_be_bytes());
    }
    digest
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::net::TcpListener;

    #[test]
    fn rfc6455_accept_key_and_loopback_echo_roundtrip() {
        // RFC 6455 §1.3 official test vector:
        assert_eq!(
            compute_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind ws loopback");
        let addr = listener.local_addr().expect("addr");

        let server = std::thread::spawn(move || {
            let (sock, _) = listener.accept().expect("accept ws");
            let mut reader = BufReader::new(sock);
            let mut key = String::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("read hdr");
                if line == "\r\n" {
                    break;
                }
                if let Some((k, v)) = line.split_once(':')
                    && k.trim().eq_ignore_ascii_case("sec-websocket-key")
                {
                    key = v.trim().to_owned();
                }
            }
            let accept = compute_accept_key(&key);
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n"
            );
            reader
                .get_mut()
                .write_all(resp.as_bytes())
                .expect("write 101");

            // Read 1 masked client text frame and echo it back unmasked.
            let mut h = [0_u8; 2];
            reader.read_exact(&mut h).expect("read ws hdr");
            let len = (h[1] & 0x7F) as usize;
            let mut mask = [0_u8; 4];
            reader.read_exact(&mut mask).expect("read mask");
            let mut payload = vec![0_u8; len];
            reader.read_exact(&mut payload).expect("read payload");
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i & 3];
            }
            let mut out = vec![0x81, payload.len() as u8];
            out.extend_from_slice(&payload);
            reader.get_mut().write_all(&out).expect("echo ws");
        });

        let mut ws = WebSocketClient::connect(&format!("ws://{addr}/rt"), Duration::from_secs(3))
            .expect("ws connect");
        ws.send(&WsMessage::Text(String::from("ping-iney")))
            .expect("ws send");
        let reply = ws.recv().expect("ws recv");
        assert_eq!(reply, WsMessage::Text(String::from("ping-iney")));
        server.join().expect("server join");
    }

    #[test]
    fn websocket_rejects_oversized_or_msb_set_frames_before_allocating() {
        // Frame claiming 1 GiB payload against a 64-byte limit must reject with InvalidData (no OOM!).
        let mut big_hdr = vec![0x82_u8, 127];
        big_hdr.extend_from_slice(&(1_u64 << 30).to_be_bytes());
        let mut cur = io::Cursor::new(big_hdr);
        let err = read_ws_frame(&mut cur, 64).expect_err("oversized ws frame must fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        // Frame with RFC 6455 illegal MSB set (u64::MAX) must fail before allocation.
        let mut msb_hdr = vec![0x82_u8, 127];
        msb_hdr.extend_from_slice(&u64::MAX.to_be_bytes());
        let mut cur2 = io::Cursor::new(msb_hdr);
        let err2 = read_ws_frame(&mut cur2, DEFAULT_MAX_WS_FRAME_BYTES)
            .expect_err("MSB-set 64-bit length must fail");
        assert_eq!(err2.kind(), io::ErrorKind::InvalidData);

        // Oversized Ping control frame (> 125 bytes) must be rejected.
        let mut ping_hdr = vec![0x89_u8, 126];
        ping_hdr.extend_from_slice(&200_u16.to_be_bytes());
        let mut cur3 = io::Cursor::new(ping_hdr);
        assert_eq!(
            read_ws_frame(&mut cur3, 1024)
                .expect_err("control frame > 125 bytes")
                .kind(),
            io::ErrorKind::InvalidData
        );
    }
}
