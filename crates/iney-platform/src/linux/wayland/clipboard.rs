//! Wayland clipboard (`wl_data_device` / `wl_data_source` / `wl_data_offer`) helpers.

use std::io::Read;
use std::os::fd::{AsRawFd, OwnedFd};

use super::super::wire::MsgBuilder;
use super::{ObjectKind, WaylandPlatform};

impl WaylandPlatform {
    pub(super) fn set_clipboard_text_impl(&mut self, text: String) {
        let (Some(manager_id), Some(device_id)) =
            (self.globals.data_device_manager, self.data_device_id)
        else {
            return;
        };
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
        // SAFETY: creating a pipe pair for Wayland clipboard data transfer.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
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

        let mut file = std::fs::File::from(read_fd);
        let mut out = String::new();
        let _ = file.read_to_string(&mut out);
        Some(out)
    }
}
