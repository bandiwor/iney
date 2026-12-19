//! Wayland clipboard (`wl_data_device` / `wl_data_source` / `wl_data_offer`) helpers.

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use super::super::wire::MsgBuilder;
use super::{ObjectKind, WaylandPlatform};

impl WaylandPlatform {
    pub(super) fn set_clipboard_text_impl(&mut self, text: String) {
        let (Some(manager_id), Some(device_id)) =
            (self.globals.data_device_manager, self.data_device_id)
        else {
            return;
        };
        if let Some(old_src) = self.clipboard_source_id.take() {
            let mut destroy = MsgBuilder::new(old_src, 1); // wl_data_source::destroy
            destroy.finish();
            self.conn.send_msg(&destroy);
            self.objects.remove(&old_src);
        }

        let src_id = self.conn.alloc_id();
        self.objects.insert(src_id, ObjectKind::DataSource);
        let mut create = MsgBuilder::new(manager_id, 0); // create_data_source
        create.u32(src_id).finish();
        self.conn.send_msg(&create);

        for mime in ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"] {
            let mut offer = MsgBuilder::new(src_id, 0); // wl_data_source::offer
            offer.string(mime).finish();
            self.conn.send_msg(&offer);
        }

        let mut set_sel = MsgBuilder::new(device_id, 1); // wl_data_device::set_selection
        set_sel.u32(src_id).u32(self.last_input_serial).finish();
        self.conn.send_msg(&set_sel);
        let _ = self.conn.flush();

        self.clipboard_source_id = Some(src_id);
        self.clipboard_owned_text = Some(text);
    }

    pub(super) fn clipboard_text_impl(&mut self) -> Option<String> {
        if let Some(owned) = &self.clipboard_owned_text
            && self.clipboard_source_id.is_some()
        {
            return Some(owned.clone());
        }
        let offer_id = self.active_selection_offer?;
        let mime = self
            .offer_mimes
            .get(&offer_id)
            .and_then(|mimes| {
                ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"]
                    .into_iter()
                    .find(|m| mimes.iter().any(|candidate| candidate == m))
            })
            .unwrap_or("text/plain;charset=utf-8");

        let mut fds = [0_i32; 2];
        // SAFETY: creating a non-blocking pipe pair for Wayland clipboard transfer.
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

        let raw_read = read_fd.as_raw_fd();
        let mut file = std::fs::File::from(read_fd);
        let mut out = Vec::new();
        let mut chunk = [0_u8; 4096];
        let deadline = Instant::now() + Duration::from_millis(250);

        loop {
            let rem_ms = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .min(250) as i32;
            let mut pfd = libc::pollfd {
                fd: raw_read,
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: polling owned clipboard read fd with bounded timeout.
            let rc = unsafe { libc::poll(&raw mut pfd, 1, rem_ms) };
            if rc <= 0 {
                break;
            }
            match file.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    out.extend_from_slice(&chunk[..n]);
                    if out.len() >= 1_048_576 {
                        break; // cap at 1 MiB safety limit
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        break;
                    }
                }
                Err(_) => break,
            }
        }

        String::from_utf8(out).ok()
    }
}
