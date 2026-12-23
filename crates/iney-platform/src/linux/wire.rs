//! Pure-Rust Wayland wire protocol transport over Unix domain sockets with `SCM_RIGHTS` fd passing.
//!
//! Zero `libwayland-client` C dependency. Implements the complete binary framing specified in
//! the Wayland protocol specification (4-byte aligned arguments, fixed 24.8, strings, arrays, fds).

use std::collections::VecDeque;
use std::env;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::ptr;

/// Wayland display singleton object ID (always 1).
pub const WL_DISPLAY_ID: u32 = 1;

/// Maximum ancillary file descriptors passed per `sendmsg`/`recvmsg` batch.
const MAX_FDS_PER_MSG: usize = 28;

/// Low-level Wayland Unix socket connection with buffered incoming/outgoing streams and fd queues.
pub struct WireConnection {
    stream: UnixStream,
    out_bytes: Vec<u8>,
    out_fds: Vec<RawFd>,
    in_bytes: Vec<u8>,
    in_offset: usize,
    in_fds: VecDeque<OwnedFd>,
    next_id: u32,
    recycled_ids: Vec<u32>,
}

impl std::fmt::Debug for WireConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireConnection")
            .field("fd", &self.stream.as_raw_fd())
            .field("next_id", &self.next_id)
            .finish_non_exhaustive()
    }
}

impl WireConnection {
    /// Connects to the active Wayland compositor via `WAYLAND_SOCKET` or `XDG_RUNTIME_DIR`/`WAYLAND_DISPLAY`.
    pub fn connect() -> io::Result<Self> {
        let stream = if let Ok(sock_str) = env::var("WAYLAND_SOCKET") {
            let fd: RawFd = sock_str.parse().map_err(|_| {
                io::Error::new(io::ErrorKind::InvalidInput, "invalid WAYLAND_SOCKET")
            })?;
            // SAFETY: WAYLAND_SOCKET transfers an open Unix socket fd to the process.
            unsafe { UnixStream::from_raw_fd(fd) }
        } else {
            let display = env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| String::from("wayland-0"));
            let path = if display.starts_with('/') {
                PathBuf::from(display)
            } else {
                let runtime_dir = env::var("XDG_RUNTIME_DIR").map_err(|_| {
                    io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR is not set")
                })?;
                PathBuf::from(runtime_dir).join(display)
            };
            UnixStream::connect(path)?
        };
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            out_bytes: Vec::with_capacity(4096),
            out_fds: Vec::new(),
            in_bytes: Vec::with_capacity(8192),
            in_offset: 0,
            in_fds: VecDeque::new(),
            next_id: 2,
            recycled_ids: Vec::new(),
        })
    }

    /// Creates a `WireConnection` from an already-connected `UnixStream` (used in unit tests).
    pub fn from_stream(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            out_bytes: Vec::with_capacity(4096),
            out_fds: Vec::new(),
            in_bytes: Vec::with_capacity(8192),
            in_offset: 0,
            in_fds: VecDeque::new(),
            next_id: 2,
            recycled_ids: Vec::new(),
        })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    /// Allocates a client-side Wayland object ID (`2..0xFEFF_FFFF`).
    pub fn alloc_id(&mut self) -> u32 {
        if let Some(id) = self.recycled_ids.pop() {
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Recycles a client-side ID after receiving `wl_display::delete_id`.
    pub fn recycle_id(&mut self, id: u32) {
        if (2..0xFF00_0000).contains(&id) {
            self.recycled_ids.push(id);
        }
    }

    /// Starts writing a Wayland wire request directly into `out_bytes` (zero heap allocation).
    #[inline]
    pub fn write_msg(&mut self, object_id: u32, opcode: u16) -> WireMsgWriter<'_> {
        let start = self.out_bytes.len();
        self.out_bytes.extend_from_slice(&object_id.to_ne_bytes());
        self.out_bytes
            .extend_from_slice(&u32::from(opcode).to_ne_bytes());
        WireMsgWriter {
            conn: self,
            start,
            opcode,
            finished: false,
        }
    }

    /// Queues a formatted Wayland request message onto the outgoing wire buffer.
    pub fn send_msg(&mut self, msg: &MsgBuilder) {
        let total_len = msg.bytes.len();
        debug_assert!(
            total_len >= 8 && u16::try_from(total_len).is_ok() && total_len.is_multiple_of(4)
        );
        self.out_bytes.extend_from_slice(&msg.bytes);
        self.out_fds.extend_from_slice(&msg.fds);
    }

    /// Flushes all queued requests and ancillary fds over the Wayland Unix socket.
    pub fn flush(&mut self) -> io::Result<()> {
        while !self.out_bytes.is_empty() {
            let fd_count = self.out_fds.len().min(MAX_FDS_PER_MSG);
            let sent = send_with_fds(
                self.stream.as_raw_fd(),
                &self.out_bytes,
                &self.out_fds[..fd_count],
            )?;
            if sent == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "wayland socket closed during flush",
                ));
            }
            self.out_bytes.drain(..sent);
            self.out_fds.drain(..fd_count);
        }
        Ok(())
    }

    /// Reads all currently available bytes and ancillary fds from the non-blocking Wayland socket.
    /// Returns `Ok(true)` if new bytes arrived, `Ok(false)` on `WouldBlock`.
    pub fn read_available(&mut self) -> io::Result<bool> {
        self.compact_input();
        let mut received_any = false;
        let mut scratch = [0_u8; 4096];

        loop {
            match recv_with_fds(self.stream.as_raw_fd(), &mut scratch, &mut self.in_fds) {
                Ok(0) => {
                    if received_any {
                        break;
                    }
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "wayland compositor disconnected",
                    ));
                }
                Ok(n) => {
                    self.in_bytes.extend_from_slice(&scratch[..n]);
                    received_any = true;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(received_any)
    }

    /// Blocks briefly until the socket becomes readable and reads available bytes (for sync roundtrips).
    pub fn read_blocking(&mut self, timeout_ms: i32) -> io::Result<()> {
        let mut pfd = libc::pollfd {
            fd: self.stream.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        loop {
            // SAFETY: valid single pollfd pointer.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
            if rc > 0 {
                let _ = self.read_available()?;
                return Ok(());
            }
            if rc == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for wayland compositor",
                ));
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    /// Pops the next complete Wayland event message into `payload_buf` (reusing its heap capacity
    /// across thousands of high-rate pointer/frame events per second).
    pub fn next_event_into(&mut self, payload_buf: &mut Vec<u8>) -> Option<(u32, u16)> {
        let remaining = self.in_bytes.len() - self.in_offset;
        if remaining < 8 {
            return None;
        }
        let header = &self.in_bytes[self.in_offset..self.in_offset + 8];
        let object_id = u32::from_ne_bytes([header[0], header[1], header[2], header[3]]);
        let size_op = u32::from_ne_bytes([header[4], header[5], header[6], header[7]]);
        let size = (size_op >> 16) as usize;
        let opcode = (size_op & 0xFFFF) as u16;

        if size < 8 || remaining < size {
            return None;
        }

        payload_buf.clear();
        payload_buf.extend_from_slice(&self.in_bytes[self.in_offset + 8..self.in_offset + size]);
        self.in_offset += size;
        if self.in_offset == self.in_bytes.len() {
            self.in_bytes.clear();
            self.in_offset = 0;
        }
        Some((object_id, opcode))
    }

    /// Pops the next complete Wayland event message from the input buffer, if available.
    pub fn next_event(&mut self) -> Option<RawEvent> {
        let mut payload = Vec::new();
        let (object_id, opcode) = self.next_event_into(&mut payload)?;
        Some(RawEvent {
            object_id,
            opcode,
            payload,
        })
    }

    /// Pops the next file descriptor received via `SCM_RIGHTS`.
    pub fn pop_fd(&mut self) -> Option<OwnedFd> {
        self.in_fds.pop_front()
    }

    fn compact_input(&mut self) {
        if self.in_offset > 0 {
            if self.in_offset >= self.in_bytes.len() {
                self.in_bytes.clear();
            } else {
                self.in_bytes.drain(..self.in_offset);
            }
            self.in_offset = 0;
        }
    }
}

/// Decoded header + payload slice for an incoming Wayland event.
#[derive(Debug, Clone)]
pub struct RawEvent {
    pub object_id: u32,
    pub opcode: u16,
    pub payload: Vec<u8>,
}

impl RawEvent {
    pub fn reader(&self) -> MsgReader<'_> {
        MsgReader {
            data: &self.payload,
            pos: 0,
        }
    }
}

/// Zero-allocation in-place Wayland wire request writer writing directly into `WireConnection`.
#[derive(Debug)]
pub struct WireMsgWriter<'a> {
    conn: &'a mut WireConnection,
    start: usize,
    opcode: u16,
    finished: bool,
}

impl WireMsgWriter<'_> {
    #[inline]
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.conn.out_bytes.extend_from_slice(&v.to_ne_bytes());
        self
    }

    #[inline]
    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.conn.out_bytes.extend_from_slice(&v.to_ne_bytes());
        self
    }

    #[inline]
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        let size = (self.conn.out_bytes.len() - self.start) as u32;
        let size_op = (size << 16) | u32::from(self.opcode);
        self.conn.out_bytes[self.start + 4..self.start + 8].copy_from_slice(&size_op.to_ne_bytes());
    }
}

impl Drop for WireMsgWriter<'_> {
    fn drop(&mut self) {
        self.finish();
    }
}

/// Builder for a single Wayland wire request message.
#[derive(Debug, Clone)]
pub struct MsgBuilder {
    bytes: Vec<u8>,
    fds: Vec<RawFd>,
}

impl MsgBuilder {
    pub fn new(object_id: u32, opcode: u16) -> Self {
        let mut bytes = Vec::with_capacity(32);
        bytes.extend_from_slice(&object_id.to_ne_bytes());
        bytes.extend_from_slice(&u32::from(opcode).to_ne_bytes());
        Self {
            bytes,
            fds: Vec::new(),
        }
    }

    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.bytes.extend_from_slice(&v.to_ne_bytes());
        self
    }

    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.bytes.extend_from_slice(&v.to_ne_bytes());
        self
    }

    pub fn fixed(&mut self, v: f32) -> &mut Self {
        let fixed = (v * 256.0).round() as i32;
        self.i32(fixed)
    }

    pub fn string(&mut self, s: &str) -> &mut Self {
        let bytes = s.as_bytes();
        let len_with_nul = (bytes.len() + 1) as u32;
        self.u32(len_with_nul);
        self.bytes.extend_from_slice(bytes);
        self.bytes.push(0);
        let pad = (4 - (self.bytes.len() & 3)) & 3;
        self.bytes.resize(self.bytes.len() + pad, 0);
        self
    }

    pub fn opt_string(&mut self, s: Option<&str>) -> &mut Self {
        match s {
            Some(v) => self.string(v),
            None => self.u32(0),
        }
    }

    pub fn array(&mut self, data: &[u8]) -> &mut Self {
        self.u32(data.len() as u32);
        self.bytes.extend_from_slice(data);
        let pad = (4 - (self.bytes.len() & 3)) & 3;
        self.bytes.resize(self.bytes.len() + pad, 0);
        self
    }

    pub fn fd(&mut self, fd: RawFd) -> &mut Self {
        self.fds.push(fd);
        self
    }

    /// Patches the message byte length into the header word.
    pub fn finish(&mut self) -> &Self {
        let size = self.bytes.len() as u32;
        let op = u32::from_ne_bytes([self.bytes[4], self.bytes[5], self.bytes[6], self.bytes[7]])
            & 0xFFFF;
        let word = (size << 16) | op;
        self.bytes[4..8].copy_from_slice(&word.to_ne_bytes());
        self
    }
}

/// Cursor reader for decoding Wayland event payload fields.
#[derive(Debug, Clone)]
pub struct MsgReader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> MsgReader<'a> {
    pub fn from_slice(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn u32(&mut self) -> Option<u32> {
        if self.pos + 4 > self.data.len() {
            return None;
        }
        let v = u32::from_ne_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos += 4;
        Some(v)
    }

    pub fn i32(&mut self) -> Option<i32> {
        self.u32().map(|v| v as i32)
    }

    pub fn fixed(&mut self) -> Option<f32> {
        self.i32().map(|v| (v as f32) / 256.0)
    }

    pub fn string(&mut self) -> Option<String> {
        let len = self.u32()? as usize;
        if len == 0 {
            return Some(String::new());
        }
        let padded = (len + 3) & !3;
        if self.pos + padded > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..self.pos + len - 1];
        self.pos += padded;
        Some(String::from_utf8_lossy(slice).into_owned())
    }

    pub fn array(&mut self) -> Option<&'a [u8]> {
        let len = self.u32()? as usize;
        let padded = (len + 3) & !3;
        if self.pos + padded > self.data.len() {
            return None;
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += padded;
        Some(slice)
    }
}

fn send_with_fds(sock: RawFd, data: &[u8], fds: &[RawFd]) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr().cast_mut().cast(),
        iov_len: data.len(),
    };

    // Reserve aligned control-message space for up to MAX_FDS_PER_MSG file descriptors.
    let mut cmsg_buf = [0_u64; 32];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;

    if !fds.is_empty() {
        let fd_bytes = std::mem::size_of_val(fds);
        // SAFETY: CMSG_SPACE/CMSG_LEN/CMSG_FIRSTHDR operate on valid buffer sizes.
        unsafe {
            let space = libc::CMSG_SPACE(fd_bytes as u32) as usize;
            assert!(space <= std::mem::size_of_val(&cmsg_buf));
            msg.msg_control = cmsg_buf.as_mut_ptr().cast();
            msg.msg_controllen = space;
            let cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(fd_bytes as u32) as usize;
            ptr::copy_nonoverlapping(fds.as_ptr().cast::<u8>(), libc::CMSG_DATA(cmsg), fd_bytes);
        }
    }

    loop {
        // SAFETY: `msg` points to live stack buffers for the duration of sendmsg.
        let rc = unsafe { libc::sendmsg(sock, &raw const msg, libc::MSG_NOSIGNAL) };
        if rc >= 0 {
            return Ok(rc as usize);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::Interrupted {
            return Err(err);
        }
    }
}

fn recv_with_fds(
    sock: RawFd,
    buf: &mut [u8],
    fds_out: &mut VecDeque<OwnedFd>,
) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: buf.as_mut_ptr().cast(),
        iov_len: buf.len(),
    };
    let mut cmsg_buf = [0_u64; 32];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &raw mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(&cmsg_buf);

    // SAFETY: `msg` points to live stack buffers; MSG_CMSG_CLOEXEC ensures received fds don't leak.
    let rc = unsafe { libc::recvmsg(sock, &raw mut msg, libc::MSG_CMSG_CLOEXEC) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: traversing kernel-populated ancillary control messages inside `cmsg_buf`.
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&raw const msg);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let header_len = libc::CMSG_LEN(0) as usize;
                let data_len = (*cmsg).cmsg_len.saturating_sub(header_len);
                let count = data_len / size_of::<RawFd>();
                let data_ptr = libc::CMSG_DATA(cmsg);
                for idx in 0..count {
                    let mut raw_fd = 0_i32;
                    ptr::copy_nonoverlapping(
                        data_ptr.add(idx * size_of::<RawFd>()),
                        (&raw mut raw_fd).cast::<u8>(),
                        size_of::<RawFd>(),
                    );
                    if raw_fd >= 0 {
                        fds_out.push_back(OwnedFd::from_raw_fd(raw_fd));
                    }
                }
            }
            cmsg = libc::CMSG_NXTHDR(&raw const msg, cmsg);
        }
    }

    Ok(rc as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_message_roundtrip_over_unix_pair() {
        let (a, b) = UnixStream::pair().expect("unix pair");
        let mut client = WireConnection::from_stream(a).expect("client");
        let mut server = WireConnection::from_stream(b).expect("server");

        let mut msg = MsgBuilder::new(42, 3);
        msg.u32(7)
            .i32(-19)
            .fixed(12.5)
            .string("iney-wayland")
            .array(&[1, 2, 3, 4, 5])
            .finish();
        client.send_msg(&msg);
        client.flush().expect("flush");

        assert!(server.read_available().expect("read"));
        let ev = server.next_event().expect("event");
        assert_eq!(ev.object_id, 42);
        assert_eq!(ev.opcode, 3);

        let mut reader = ev.reader();
        assert_eq!(reader.u32(), Some(7));
        assert_eq!(reader.i32(), Some(-19));
        assert!((reader.fixed().expect("fixed") - 12.5).abs() < 1e-3);
        assert_eq!(reader.string().as_deref(), Some("iney-wayland"));
        assert_eq!(reader.array(), Some(&[1_u8, 2, 3, 4, 5][..]));
    }
}
