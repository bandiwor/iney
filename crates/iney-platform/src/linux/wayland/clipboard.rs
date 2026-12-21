//! Wayland clipboard & OS drag-and-drop (`wl_data_device` / `wl_data_source` / `wl_data_offer`) helpers.

use std::io::Read;
use std::num::NonZeroU32;
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::time::{Duration, Instant};

use iney_math::Point;

use super::super::wire::MsgBuilder;
use super::{DndOfferState, ObjectKind, WaylandPlatform};
use crate::{PlatformEvent, parse_uri_list};

/// Hard cap for a single Wayland clipboard transfer (`1 MiB`). Transfers exceeding this limit fail
/// cleanly instead of silently delivering truncated UTF-8 text.
pub const MAX_CLIPBOARD_BYTES: usize = 1_048_576;

/// Result of initiating a non-blocking Wayland clipboard read via [`WaylandPlatform::begin_clipboard_read`].
#[derive(Debug)]
pub enum ClipboardRead {
    /// Clipboard text owned by this process is immediately available with zero IPC wait.
    Ready(String),
    /// An external compositor data offer transfer is in progress; monitor its `raw_fd()` in the
    /// event loop reactor and call [`PendingClipboard::poll_read`].
    Pending(PendingClipboard),
    /// No clipboard selection is currently available.
    Empty,
}

/// Outcome of one non-blocking read step on [`PendingClipboard`].
#[derive(Debug)]
pub enum ClipboardPoll {
    /// Transfer still waiting for more bytes from the peer application.
    Pending,
    /// Full transfer completed with valid UTF-8 text (EOF reached within size & time limits).
    Ready(String),
    /// Transfer exceeded `MAX_CLIPBOARD_BYTES`, timed out, errored, or contained invalid UTF-8.
    Aborted,
}

/// Non-blocking Wayland clipboard transfer state driven by the `iney-runtime` reactor.
#[derive(Debug)]
pub struct PendingClipboard {
    file: std::fs::File,
    buf: Vec<u8>,
    deadline: Instant,
    max_bytes: usize,
}

impl PendingClipboard {
    #[inline]
    pub fn raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    #[inline]
    pub fn remaining_timeout(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Drains all currently readable bytes without blocking.
    pub fn poll_read(&mut self) -> ClipboardPoll {
        let mut chunk = [0_u8; 4096];
        loop {
            match self.file.read(&mut chunk) {
                Ok(0) => {
                    let bytes = std::mem::take(&mut self.buf);
                    return match String::from_utf8(bytes) {
                        Ok(s) => ClipboardPoll::Ready(s),
                        Err(_) => ClipboardPoll::Aborted,
                    };
                }
                Ok(n) => {
                    if self.buf.len().saturating_add(n) > self.max_bytes {
                        self.buf.clear();
                        return ClipboardPoll::Aborted;
                    }
                    self.buf.extend_from_slice(&chunk[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= self.deadline {
                        self.buf.clear();
                        return ClipboardPoll::Aborted;
                    }
                    return ClipboardPoll::Pending;
                }
                Err(_) => {
                    self.buf.clear();
                    return ClipboardPoll::Aborted;
                }
            }
        }
    }
}

impl WaylandPlatform {
    pub(super) fn set_clipboard_text_impl(&mut self, text: String) {
        let (Some(manager_id), Some(device_id)) =
            (self.globals.data_device_manager, self.data_device_id)
        else {
            return;
        };
        if let Some(old_src) = self.clipboard_source_id.take().map(NonZeroU32::get) {
            let mut destroy = MsgBuilder::new(old_src, 1); // wl_data_source::destroy
            destroy.finish();
            self.conn.send_msg(&destroy);
            self.objects.remove(&old_src);
        }

        let src_id = self.conn.alloc_id();
        self.objects.insert(src_id, ObjectKind::DataSource);
        let mut create = MsgBuilder::new(manager_id.get(), 0); // create_data_source
        create.u32(src_id).finish();
        self.conn.send_msg(&create);

        for mime in ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"] {
            let mut offer = MsgBuilder::new(src_id, 0); // wl_data_source::offer
            offer.string(mime).finish();
            self.conn.send_msg(&offer);
        }

        let mut set_sel = MsgBuilder::new(device_id.get(), 1); // wl_data_device::set_selection
        set_sel.u32(src_id).u32(self.last_input_serial).finish();
        self.conn.send_msg(&set_sel);
        let _ = self.conn.flush();

        self.clipboard_source_id = NonZeroU32::new(src_id);
        self.clipboard_owned_text = Some(text);
    }

    /// Starts a non-blocking clipboard read so the UI event loop never stalls waiting on external
    /// Wayland apps. Returns [`ClipboardRead::Pending`] whose fd can be registered in `Reactor`.
    pub fn begin_clipboard_read(&mut self) -> ClipboardRead {
        if let Some(owned) = &self.clipboard_owned_text
            && self.clipboard_source_id.is_some()
        {
            return ClipboardRead::Ready(owned.clone());
        }
        let Some(offer_id) = self.active_selection_offer.map(NonZeroU32::get) else {
            return ClipboardRead::Empty;
        };
        let mime = self
            .offer_mimes
            .get(&offer_id)
            .and_then(|mimes| {
                ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                    .into_iter()
                    .find(|m| mimes.iter().any(|candidate| candidate == m))
            })
            .unwrap_or("text/plain;charset=utf-8")
            .to_owned();
        match self.start_offer_pipe(offer_id, &mime, Duration::from_millis(500)) {
            Some(pending) => ClipboardRead::Pending(pending),
            None => ClipboardRead::Empty,
        }
    }

    fn start_offer_pipe(
        &mut self,
        offer_id: u32,
        mime: &str,
        timeout: Duration,
    ) -> Option<PendingClipboard> {
        let mut fds = [0_i32; 2];
        // SAFETY: creating a non-blocking pipe pair for Wayland data offer transfer.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } < 0 {
            return None;
        }
        // SAFETY: fds[0] and fds[1] are newly created owned pipe fds.
        let (read_fd, write_fd) = unsafe {
            (
                <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fds[0]),
                <OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fds[1]),
            )
        };

        let mut req = MsgBuilder::new(offer_id, 1); // wl_data_offer::receive
        req.string(mime).fd(write_fd.as_raw_fd()).finish();
        self.conn.send_msg(&req);
        let _ = self.conn.flush();
        drop(write_fd);

        Some(PendingClipboard {
            file: std::fs::File::from(read_fd),
            buf: Vec::new(),
            deadline: Instant::now() + timeout,
            max_bytes: MAX_CLIPBOARD_BYTES,
        })
    }

    pub(super) fn clipboard_text_impl(&mut self) -> Option<String> {
        if let Some(owned) = &self.clipboard_owned_text
            && self.clipboard_source_id.is_some()
        {
            return Some(owned.clone());
        }
        let offer_id = self.active_selection_offer?.get();
        let mime = self
            .offer_mimes
            .get(&offer_id)
            .and_then(|mimes| {
                ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                    .into_iter()
                    .find(|m| mimes.iter().any(|candidate| candidate == m))
            })
            .unwrap_or("text/plain;charset=utf-8")
            .to_owned();
        self.receive_offer_string(offer_id, &mime)
    }

    pub(super) fn receive_offer_string(&mut self, offer_id: u32, mime: &str) -> Option<String> {
        let mut pending = self.start_offer_pipe(offer_id, mime, Duration::from_millis(300))?;
        let raw_read = pending.raw_fd();

        loop {
            match pending.poll_read() {
                ClipboardPoll::Ready(s) => return Some(s),
                ClipboardPoll::Aborted => return None,
                ClipboardPoll::Pending => {}
            }
            let rem_ms = pending.remaining_timeout().as_millis().min(300) as i32;
            if rem_ms <= 0 {
                return None;
            }
            let mut pfd = libc::pollfd {
                fd: raw_read,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polling owned transfer read fd with bounded timeout.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, rem_ms) };
            if rc <= 0 {
                return None; // Distinguish timeout/error from complete EOF; never return truncated text.
            }
        }
    }

    pub(super) fn handle_dnd_enter(
        &mut self,
        serial: u32,
        surface_id: u32,
        position: Point,
        offer_id: u32,
    ) {
        self.destroy_active_dnd_offer();
        let Some(&window) = self.surface_to_window.get(&surface_id) else {
            return;
        };
        if offer_id == 0 {
            return;
        }
        let preferred_mime = self.offer_mimes.get(&offer_id).and_then(|mimes| {
            ["text/uri-list", "text/plain;charset=utf-8", "text/plain"]
                .into_iter()
                .find(|m| mimes.iter().any(|cand| cand == m))
                .map(str::to_owned)
        });

        let mut accept = MsgBuilder::new(offer_id, 0); // wl_data_offer::accept
        accept
            .u32(serial)
            .opt_string(preferred_mime.as_deref())
            .finish();
        self.conn.send_msg(&accept);

        if self.data_device_manager_version >= 3 {
            // Copy = 1, Move = 2 -> request Copy (1) when we accept a MIME type.
            let actions = u32::from(preferred_mime.is_some());
            let mut set_act = MsgBuilder::new(offer_id, 4); // wl_data_offer::set_actions
            set_act.u32(actions).u32(actions).finish();
            self.conn.send_msg(&set_act);
        }
        let _ = self.conn.flush();

        self.dnd_offer = Some(DndOfferState {
            offer_id,
            window,
            serial,
            position,
            accepted_mime: preferred_mime,
        });
        self.pending_events
            .push(PlatformEvent::FileDragEntered { window, position });
    }

    pub(super) fn handle_dnd_motion(&mut self, position: Point) {
        if let Some(offer) = self.dnd_offer.as_mut() {
            offer.position = position;
            let offer_id = offer.offer_id;
            let serial = offer.serial;
            let mime = offer.accepted_mime.clone();
            let window = offer.window;

            let mut accept = MsgBuilder::new(offer_id, 0);
            accept.u32(serial).opt_string(mime.as_deref()).finish();
            self.conn.send_msg(&accept);

            self.pending_events
                .push(PlatformEvent::FileDragMoved { window, position });
        }
    }

    pub(super) fn handle_dnd_leave(&mut self) {
        if let Some(offer) = self.dnd_offer.take() {
            let window = offer.window;
            self.destroy_offer_id(offer.offer_id);
            self.pending_events
                .push(PlatformEvent::FileDragLeft { window });
        }
    }

    pub(super) fn handle_dnd_drop(&mut self) {
        let Some(offer) = self.dnd_offer.take() else {
            return;
        };
        let mime = offer
            .accepted_mime
            .clone()
            .unwrap_or_else(|| String::from("text/uri-list"));
        let raw = self.receive_offer_string(offer.offer_id, &mime);
        if self.data_device_manager_version >= 3 {
            let mut finish = MsgBuilder::new(offer.offer_id, 3); // wl_data_offer::finish
            finish.finish();
            self.conn.send_msg(&finish);
        }
        self.destroy_offer_id(offer.offer_id);
        let _ = self.conn.flush();

        let paths = raw.as_deref().map(parse_uri_list).unwrap_or_default();
        self.pending_events.push(PlatformEvent::FilesDropped {
            window: offer.window,
            position: offer.position,
            paths,
        });
    }

    fn destroy_active_dnd_offer(&mut self) {
        if let Some(old) = self.dnd_offer.take() {
            self.destroy_offer_id(old.offer_id);
        }
    }

    fn destroy_offer_id(&mut self, offer_id: u32) {
        if self.active_selection_offer.map(NonZeroU32::get) == Some(offer_id) {
            return;
        }
        let mut destroy = MsgBuilder::new(offer_id, 2); // wl_data_offer::destroy
        destroy.finish();
        self.conn.send_msg(&destroy);
        self.offer_mimes.remove(&offer_id);
        self.objects.remove(&offer_id);
    }
}
