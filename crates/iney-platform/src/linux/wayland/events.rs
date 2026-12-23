//! Wayland incoming wire event dispatch: registry, xdg-shell, input, clipboard offers, and IME.

use std::io::{self, Write};
use std::num::NonZeroU32;
use std::os::fd::AsRawFd;

use iney_math::{Point, Size};

use super::super::wire::{MsgBuilder, MsgReader};
use super::{BTN_EXTRA, BTN_LEFT, BTN_MIDDLE, BTN_RIGHT, BTN_SIDE, ObjectKind, WaylandPlatform};
use crate::{DecorationMode, ImeEvent, MouseButton, PlatformEvent, TouchPhase};

impl WaylandPlatform {
    pub(super) fn process_buffered_events(&mut self) -> io::Result<()> {
        let mut payload = std::mem::take(&mut self.event_payload_scratch);
        let res = (|| {
            while let Some((object_id, opcode)) = self.conn.next_event_into(&mut payload) {
                let Some(kind) = self.objects.get(&object_id).copied() else {
                    continue;
                };
                self.handle_event(object_id, kind, opcode, &payload)?;
            }
            Ok(())
        })();
        self.event_payload_scratch = payload;
        res
    }

    fn handle_event(
        &mut self,
        obj_id: u32,
        kind: ObjectKind,
        opcode: u16,
        payload: &[u8],
    ) -> io::Result<()> {
        let mut r = MsgReader::from_slice(payload);

        match kind {
            ObjectKind::Display => match opcode {
                0 => {
                    let target = r.u32().unwrap_or(0);
                    let code = r.u32().unwrap_or(0);
                    let message = r.string().unwrap_or_default();
                    return Err(io::Error::other(format!(
                        "Wayland protocol error on object {target} (code {code}): {message}"
                    )));
                }
                1 => {
                    if let Some(deleted) = r.u32() {
                        self.objects.remove(&deleted);
                        self.conn.recycle_id(deleted);
                    }
                }
                _ => {}
            },
            ObjectKind::Registry => {
                if opcode == 0
                    && let (Some(name), Some(iface), Some(version)) = (r.u32(), r.string(), r.u32())
                {
                    self.bind_global_if_needed(obj_id, name, &iface, version);
                }
            }
            ObjectKind::SyncCallback => {
                if opcode == 0 {
                    self.sync_done.insert(obj_id);
                }
            }
            ObjectKind::FrameCallback(window) => {
                if opcode == 0 {
                    let time_ms = u64::from(r.u32().unwrap_or(0));
                    if let Some(win) = self.windows.get_mut(&window) {
                        win.frame_callback_pending = false;
                        if win.redraw_requested {
                            self.pending_events.push(PlatformEvent::RedrawRequested {
                                window,
                                present_time_ns: time_ms * 1_000_000,
                            });
                        }
                    }
                }
            }
            ObjectKind::PresentationFeedback(window) => {
                if opcode == 1 {
                    let tv_sec_hi = u64::from(r.u32().unwrap_or(0));
                    let tv_sec_lo = u64::from(r.u32().unwrap_or(0));
                    let tv_nsec = u64::from(r.u32().unwrap_or(0));
                    let present_ns = ((tv_sec_hi << 32) | tv_sec_lo) * 1_000_000_000 + tv_nsec;
                    if let Some(win) = self.windows.get(&window)
                        && win.redraw_requested
                        && !win.frame_callback_pending
                    {
                        self.pending_events.push(PlatformEvent::RedrawRequested {
                            window,
                            present_time_ns: present_ns,
                        });
                    }
                }
            }
            ObjectKind::Buffer => {
                if opcode == 0 {
                    self.busy_buffers.remove(&obj_id);
                }
            }
            ObjectKind::ShmBuffer(window, slot_idx) => {
                if opcode == 0
                    && let Some(win) = self.windows.get_mut(&window)
                    && let Some(slot) = win.shm_slots.get_mut(usize::from(slot_idx))
                    && let Some(s) = slot.as_mut()
                    && s.buffer_id == obj_id
                {
                    s.busy = false;
                }
            }
            ObjectKind::XdgWmBase => {
                if opcode == 0
                    && let Some(serial) = r.u32()
                {
                    let mut pong = MsgBuilder::new(obj_id, 3); // xdg_wm_base::pong
                    pong.u32(serial).finish();
                    self.conn.send_msg(&pong);
                }
            }
            ObjectKind::XdgToplevel(window) => match opcode {
                0 => {
                    let w = r.i32().unwrap_or(0);
                    let h = r.i32().unwrap_or(0);
                    if let Some(win) = self.windows.get_mut(&window)
                        && w > 0
                        && h > 0
                    {
                        win.pending_size = Size::new(w as f32, h as f32);
                    }
                }
                1 => {
                    self.pending_events
                        .push(PlatformEvent::CloseRequested { window });
                }
                _ => {}
            },
            ObjectKind::XdgSurface(window) => {
                if opcode == 0
                    && let Some(serial) = r.u32()
                {
                    let mut ack = MsgBuilder::new(obj_id, 4); // xdg_surface::ack_configure
                    ack.u32(serial).finish();
                    self.conn.send_msg(&ack);

                    if let Some(win) = self.windows.get_mut(&window) {
                        let first_configure = !win.configured;
                        win.configured = true;
                        let resized = win.pending_size != win.logical_size;
                        win.logical_size = win.pending_size;
                        if first_configure || resized {
                            self.pending_events.push(PlatformEvent::Resized {
                                window,
                                logical_size: win.logical_size,
                                scale_factor: win.scale_factor,
                            });
                            self.pending_events.push(PlatformEvent::RedrawRequested {
                                window,
                                present_time_ns: 0,
                            });
                        }
                    }
                }
            }
            ObjectKind::ToplevelDecoration(window) => {
                if opcode == 0
                    && let Some(mode_raw) = r.u32()
                {
                    let mode = if mode_raw == 2 {
                        DecorationMode::ServerSide
                    } else {
                        DecorationMode::ClientSide
                    };
                    if let Some(win) = self.windows.get_mut(&window) {
                        win.decoration_mode = mode;
                    }
                    self.pending_events
                        .push(PlatformEvent::DecorationModeChanged { window, mode });
                }
            }
            ObjectKind::FractionalScale(window) => {
                if opcode == 0
                    && let Some(scale_120) = r.u32()
                    && scale_120 > 0
                {
                    let scale = (scale_120 as f32) / 120.0;
                    if let Some(win) = self.windows.get_mut(&window)
                        && (win.scale_factor - scale).abs() > 1e-4
                    {
                        win.scale_factor = scale;
                        self.pending_events.push(PlatformEvent::Resized {
                            window,
                            logical_size: win.logical_size,
                            scale_factor: scale,
                        });
                    }
                }
            }
            ObjectKind::Surface(window) => {
                // preferred_buffer_scale (v6 fallback if fractional_scale is unavailable)
                if opcode == 2
                    && let Some(factor) = r.i32()
                    && factor > 0
                    && let Some(win) = self.windows.get_mut(&window)
                    && win.fractional_scale_id.is_none()
                {
                    let scale = factor as f32;
                    if (win.scale_factor - scale).abs() > 1e-4 {
                        win.scale_factor = scale;
                        self.pending_events.push(PlatformEvent::Resized {
                            window,
                            logical_size: win.logical_size,
                            scale_factor: scale,
                        });
                    }
                }
            }
            ObjectKind::Seat => {
                if opcode == 0
                    && let Some(caps) = r.u32()
                {
                    self.handle_seat_capabilities(obj_id, caps);
                }
            }
            ObjectKind::Pointer => self.handle_pointer_event(opcode, &mut r),
            ObjectKind::Keyboard => self.handle_keyboard_event(opcode, &mut r),
            ObjectKind::Touch => self.handle_touch_event(opcode, &mut r),
            ObjectKind::LinuxDmabuf => {
                if (opcode == 0 || opcode == 1)
                    && let Some(fmt) = r.u32()
                {
                    self.dmabuf_formats.insert(fmt);
                }
            }
            ObjectKind::DataDevice => match opcode {
                0 => {
                    // data_offer(new_id)
                    if let Some(offer_id) = r.u32() {
                        self.objects.insert(offer_id, ObjectKind::DataOffer);
                        self.offer_mimes.insert(offer_id, Vec::new());
                    }
                }
                1 => {
                    // enter(serial: uint, surface: object, x: fixed, y: fixed, id: object)
                    let serial = r.u32().unwrap_or(0);
                    let surface_id = r.u32().unwrap_or(0);
                    let x = r.fixed().unwrap_or(0.0);
                    let y = r.fixed().unwrap_or(0.0);
                    let offer_id = r.u32().unwrap_or(0);
                    self.handle_dnd_enter(serial, surface_id, Point::new(x, y), offer_id);
                }
                2 => {
                    // leave()
                    self.handle_dnd_leave();
                }
                3 => {
                    // motion(time: uint, x: fixed, y: fixed)
                    let _time = r.u32();
                    let x = r.fixed().unwrap_or(0.0);
                    let y = r.fixed().unwrap_or(0.0);
                    self.handle_dnd_motion(Point::new(x, y));
                }
                4 => {
                    // drop()
                    self.handle_dnd_drop();
                }
                5 => {
                    // selection(offer_id)
                    let offer_id = r.u32().unwrap_or(0);
                    if let Some(old_offer) = self.active_selection_offer.map(NonZeroU32::get)
                        && old_offer != offer_id
                    {
                        let mut destroy = MsgBuilder::new(old_offer, 2); // wl_data_offer::destroy
                        destroy.finish();
                        self.conn.send_msg(&destroy);
                        self.offer_mimes.remove(&old_offer);
                        self.objects.remove(&old_offer);
                    }
                    self.active_selection_offer = NonZeroU32::new(offer_id);
                }
                _ => {}
            },
            ObjectKind::DataOffer => {
                if opcode == 0
                    && let Some(mime) = r.string()
                {
                    self.offer_mimes.entry(obj_id).or_default().push(mime);
                }
            }
            ObjectKind::DataSource => {
                if opcode == 1 {
                    // send(mime_type, fd)
                    let _mime = r.string();
                    if let Some(fd) = self.conn.pop_fd()
                        && let Some(text) = &self.clipboard_owned_text
                    {
                        let mut file = std::fs::File::from(fd);
                        let _ = file.write_all(text.as_bytes());
                    }
                } else if opcode == 2 {
                    // cancelled
                    if self.clipboard_source_id.map(NonZeroU32::get) == Some(obj_id) {
                        self.clipboard_source_id = None;
                    }
                    let mut destroy = MsgBuilder::new(obj_id, 1); // wl_data_source::destroy
                    destroy.finish();
                    self.conn.send_msg(&destroy);
                    self.objects.remove(&obj_id);
                }
            }
            ObjectKind::TextInput => self.handle_text_input_event(opcode, &mut r),
            _ => {}
        }
        Ok(())
    }

    fn bind_global_if_needed(&mut self, reg_id: u32, name: u32, iface: &str, version: u32) {
        let (target_ver, kind) = match iface {
            "wl_compositor" => (version.min(6), ObjectKind::Compositor),
            "wl_shm" => (version.min(1), ObjectKind::Shm),
            "wl_seat" => (version.min(8), ObjectKind::Seat),
            "wl_data_device_manager" => (version.min(3), ObjectKind::DataDeviceManager),
            "xdg_wm_base" => (version.min(6), ObjectKind::XdgWmBase),
            "zxdg_decoration_manager_v1" => (version.min(1), ObjectKind::DecorationManager),
            "wp_viewporter" => (version.min(1), ObjectKind::Viewporter),
            "wp_fractional_scale_manager_v1" => {
                (version.min(1), ObjectKind::FractionalScaleManager)
            }
            "wp_cursor_shape_manager_v1" => (version.min(1), ObjectKind::CursorShapeManager),
            "zwp_linux_dmabuf_v1" => (version.min(4), ObjectKind::LinuxDmabuf),
            "wp_presentation" => (version.min(1), ObjectKind::Presentation),
            "zwp_text_input_manager_v3" => (version.min(1), ObjectKind::TextInputManager),
            _ => return,
        };

        let id = self.conn.alloc_id();
        self.objects.insert(id, kind);
        // wl_registry::bind(name: uint, interface: string, version: uint, new_id: uint)
        let mut msg = MsgBuilder::new(reg_id, 0);
        msg.u32(name).string(iface).u32(target_ver).u32(id).finish();
        self.conn.send_msg(&msg);

        let nz = NonZeroU32::new(id);
        match kind {
            ObjectKind::Compositor => self.globals.compositor = nz,
            ObjectKind::Shm => self.globals.shm = nz,
            ObjectKind::Seat => self.globals.seat = nz,
            ObjectKind::DataDeviceManager => {
                self.globals.data_device_manager = nz;
                self.data_device_manager_version = target_ver;
            }
            ObjectKind::XdgWmBase => self.globals.xdg_wm_base = nz,
            ObjectKind::DecorationManager => self.globals.decoration_manager = nz,
            ObjectKind::Viewporter => self.globals.viewporter = nz,
            ObjectKind::FractionalScaleManager => self.globals.fractional_scale_manager = nz,
            ObjectKind::CursorShapeManager => self.globals.cursor_shape_manager = nz,
            ObjectKind::LinuxDmabuf => self.globals.linux_dmabuf = nz,
            ObjectKind::Presentation => self.globals.presentation = nz,
            ObjectKind::TextInputManager => self.globals.text_input_manager = nz,
            _ => {}
        }
    }

    fn handle_seat_capabilities(&mut self, seat_id: u32, caps: u32) {
        // Bit 0: pointer, Bit 1: keyboard, Bit 2: touch
        if (caps & 1) != 0 && self.pointer_id.is_none() {
            let pid = self.conn.alloc_id();
            self.objects.insert(pid, ObjectKind::Pointer);
            let mut req = MsgBuilder::new(seat_id, 0); // get_pointer
            req.u32(pid).finish();
            self.conn.send_msg(&req);
            self.pointer_id = NonZeroU32::new(pid);

            if let Some(csm_id) = self.globals.cursor_shape_manager {
                let csd_id = self.conn.alloc_id();
                self.objects.insert(csd_id, ObjectKind::CursorShapeDevice);
                let mut creq = MsgBuilder::new(csm_id.get(), 1); // get_pointer
                creq.u32(csd_id).u32(pid).finish();
                self.conn.send_msg(&creq);
                self.cursor_shape_device_id = NonZeroU32::new(csd_id);
            }
        }
        if (caps & 2) != 0 && self.keyboard_id.is_none() {
            let kid = self.conn.alloc_id();
            self.objects.insert(kid, ObjectKind::Keyboard);
            let mut req = MsgBuilder::new(seat_id, 1); // get_keyboard
            req.u32(kid).finish();
            self.conn.send_msg(&req);
            self.keyboard_id = NonZeroU32::new(kid);
        }
        if (caps & 4) != 0 && self.touch_id.is_none() {
            let tid = self.conn.alloc_id();
            self.objects.insert(tid, ObjectKind::Touch);
            let mut req = MsgBuilder::new(seat_id, 2); // get_touch
            req.u32(tid).finish();
            self.conn.send_msg(&req);
            self.touch_id = NonZeroU32::new(tid);
        }
    }

    fn handle_pointer_event(&mut self, opcode: u16, r: &mut MsgReader<'_>) {
        match opcode {
            0 => {
                // enter(serial, surface, x, y)
                let serial = r.u32().unwrap_or(0);
                let surf = r.u32().unwrap_or(0);
                let x = r.fixed().unwrap_or(0.0);
                let y = r.fixed().unwrap_or(0.0);
                self.pointer_enter_serial = serial;
                self.last_input_serial = serial;
                self.pointer_pos = Point::new(x, y);
                self.pointer_focus = self.surface_to_window.get(&surf).copied();
                if let Some(window) = self.pointer_focus {
                    if let Some(xkb) = &self.xkb {
                        self.pending_events.push(PlatformEvent::ModifiersChanged {
                            window,
                            modifiers: xkb.modifiers(),
                        });
                    }
                    self.pending_events.push(PlatformEvent::PointerMoved {
                        window,
                        position: self.pointer_pos,
                    });
                }
            }
            1 => {
                // leave(serial, surface)
                let _serial = r.u32();
                let surf = r.u32().unwrap_or(0);
                if let Some(window) = self.surface_to_window.get(&surf).copied() {
                    if self.pointer_focus == Some(window) {
                        self.pointer_focus = None;
                    }
                    self.pending_events
                        .push(PlatformEvent::PointerLeft { window });
                }
            }
            2 => {
                // motion(time, x, y)
                let _time = r.u32();
                let x = r.fixed().unwrap_or(0.0);
                let y = r.fixed().unwrap_or(0.0);
                self.pointer_pos = Point::new(x, y);
                if let Some(window) = self.pointer_focus {
                    self.pending_events.push(PlatformEvent::PointerMoved {
                        window,
                        position: self.pointer_pos,
                    });
                }
            }
            3 => {
                // button(serial, time, button, state)
                let serial = r.u32().unwrap_or(0);
                let _time = r.u32();
                let btn = r.u32().unwrap_or(0);
                let state = r.u32().unwrap_or(0);
                self.last_input_serial = serial;
                let button = match btn {
                    BTN_LEFT => MouseButton::Left,
                    BTN_RIGHT => MouseButton::Right,
                    BTN_MIDDLE => MouseButton::Middle,
                    BTN_SIDE => MouseButton::Back,
                    BTN_EXTRA => MouseButton::Forward,
                    other => MouseButton::Other(other as u16),
                };
                if let Some(window) = self.pointer_focus {
                    self.pending_events.push(PlatformEvent::PointerButton {
                        window,
                        button,
                        pressed: state == 1,
                        position: self.pointer_pos,
                    });
                }
            }
            4 => {
                // axis(time, axis, value): axis 0 = vertical, 1 = horizontal
                let _time = r.u32();
                let axis = r.u32().unwrap_or(0);
                let val = r.fixed().unwrap_or(0.0);
                if let Some(window) = self.pointer_focus {
                    let (dx, dy) = if axis == 0 { (0.0, val) } else { (val, 0.0) };
                    self.pending_events.push(PlatformEvent::Scroll {
                        window,
                        delta_x: dx,
                        delta_y: dy,
                        is_discrete: false,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_keyboard_event(&mut self, opcode: u16, r: &mut MsgReader<'_>) {
        match opcode {
            0 => {
                // keymap(format, fd, size)
                let format = r.u32().unwrap_or(0);
                let size = r.u32().unwrap_or(0) as usize;
                if let Some(fd) = self.conn.pop_fd()
                    && format == 1
                    && let Some(xkb) = &mut self.xkb
                {
                    let _ = xkb.load_keymap_fd(fd.as_raw_fd(), size);
                }
            }
            1 => {
                // enter(serial, surface, keys)
                let serial = r.u32().unwrap_or(0);
                let surf = r.u32().unwrap_or(0);
                self.last_input_serial = serial;
                self.keyboard_focus = self.surface_to_window.get(&surf).copied();
                if let Some(window) = self.keyboard_focus {
                    self.pending_events.push(PlatformEvent::FocusChanged {
                        window,
                        focused: true,
                    });
                }
            }
            2 => {
                // leave(serial, surface)
                let _serial = r.u32();
                let surf = r.u32().unwrap_or(0);
                if let Some(window) = self.surface_to_window.get(&surf).copied() {
                    if self.keyboard_focus == Some(window) {
                        self.keyboard_focus = None;
                    }
                    self.pending_events.push(PlatformEvent::FocusChanged {
                        window,
                        focused: false,
                    });
                }
            }
            3 => {
                // key(serial, time, key, state)
                let serial = r.u32().unwrap_or(0);
                let _time = r.u32();
                let evdev_key = r.u32().unwrap_or(0);
                let state = r.u32().unwrap_or(0);
                self.last_input_serial = serial;
                if let Some(window) = self.keyboard_focus {
                    let pressed = state == 1 || state == 2;
                    let repeat = state == 2;
                    let (key, text, modifiers) = if let Some(xkb) = &self.xkb {
                        let (k, t) = xkb.translate_key(evdev_key, pressed);
                        (k, t, xkb.modifiers())
                    } else {
                        (
                            crate::Key::Unknown(evdev_key),
                            None,
                            crate::Modifiers::default(),
                        )
                    };
                    self.pending_events.push(PlatformEvent::KeyInput {
                        window,
                        key,
                        pressed,
                        repeat,
                        modifiers,
                        text,
                    });
                }
            }
            4 => {
                // modifiers(serial, depressed, latched, locked, group)
                let _serial = r.u32();
                let depressed = r.u32().unwrap_or(0);
                let latched = r.u32().unwrap_or(0);
                let locked = r.u32().unwrap_or(0);
                let group = r.u32().unwrap_or(0);
                if let Some(xkb) = &mut self.xkb {
                    xkb.update_modifiers(depressed, latched, locked, group);
                    if let Some(window) = self.keyboard_focus.or(self.pointer_focus) {
                        self.pending_events.push(PlatformEvent::ModifiersChanged {
                            window,
                            modifiers: xkb.modifiers(),
                        });
                    }
                }
            }
            5 => {
                // repeat_info(rate: int32, delay: int32)
                if let (Some(rate), Some(delay)) = (r.i32(), r.i32()) {
                    self.key_repeat_rate = rate.max(0);
                    self.key_repeat_delay_ms = delay.max(50);
                }
            }
            _ => {}
        }
    }

    fn handle_touch_event(&mut self, opcode: u16, r: &mut MsgReader<'_>) {
        match opcode {
            0 => {
                // down(serial, time, surface, id, x, y)
                let serial = r.u32().unwrap_or(0);
                let _time = r.u32();
                let surf = r.u32().unwrap_or(0);
                let id = r.i32().unwrap_or(0);
                let x = r.fixed().unwrap_or(0.0);
                let y = r.fixed().unwrap_or(0.0);
                self.last_input_serial = serial;
                if let Some(&window) = self.surface_to_window.get(&surf) {
                    self.touch_focus.insert(id, window);
                    self.pending_events.push(PlatformEvent::Touch {
                        window,
                        id,
                        phase: TouchPhase::Started,
                        position: Point::new(x, y),
                    });
                }
            }
            1 => {
                // up(serial, time, id)
                let _serial = r.u32();
                let _time = r.u32();
                let id = r.i32().unwrap_or(0);
                if let Some(window) = self.touch_focus.remove(&id) {
                    self.pending_events.push(PlatformEvent::Touch {
                        window,
                        id,
                        phase: TouchPhase::Ended,
                        position: Point::ZERO,
                    });
                }
            }
            2 => {
                // motion(time, id, x, y)
                let _time = r.u32();
                let id = r.i32().unwrap_or(0);
                let x = r.fixed().unwrap_or(0.0);
                let y = r.fixed().unwrap_or(0.0);
                if let Some(&window) = self.touch_focus.get(&id) {
                    self.pending_events.push(PlatformEvent::Touch {
                        window,
                        id,
                        phase: TouchPhase::Moved,
                        position: Point::new(x, y),
                    });
                }
            }
            4 => {
                // cancel
                for (id, window) in self.touch_focus.drain() {
                    self.pending_events.push(PlatformEvent::Touch {
                        window,
                        id,
                        phase: TouchPhase::Cancelled,
                        position: Point::ZERO,
                    });
                }
            }
            _ => {}
        }
    }

    fn handle_text_input_event(&mut self, opcode: u16, r: &mut MsgReader<'_>) {
        match opcode {
            0 => {
                let surf = r.u32().unwrap_or(0);
                self.ime_focus = self.surface_to_window.get(&surf).copied();
                if let Some(window) = self.ime_focus {
                    self.pending_events.push(PlatformEvent::Ime {
                        window,
                        event: ImeEvent::Enabled,
                    });
                }
            }
            1 => {
                if let Some(window) = self.ime_focus.take() {
                    self.pending_events.push(PlatformEvent::Ime {
                        window,
                        event: ImeEvent::Disabled,
                    });
                }
            }
            2 => {
                // preedit_string(text, cursor_begin, cursor_end)
                let text = r.string().unwrap_or_default();
                let begin = r.i32().unwrap_or(-1);
                let end = r.i32().unwrap_or(-1);
                self.pending_ime.preedit_text = text;
                self.pending_ime.preedit_cursor = if begin >= 0 && end >= 0 {
                    Some((begin as usize, end as usize))
                } else {
                    None
                };
            }
            3 => {
                // commit_string(text)
                self.pending_ime.commit_text = r.string();
            }
            5 => {
                // done(serial) -> commit pending IME state atomically
                if let Some(window) = self.ime_focus {
                    if let Some(committed) = self.pending_ime.commit_text.take() {
                        self.pending_events.push(PlatformEvent::Ime {
                            window,
                            event: ImeEvent::Commit(committed),
                        });
                    }
                    let preedit = std::mem::take(&mut self.pending_ime.preedit_text);
                    let cursor = self.pending_ime.preedit_cursor.take();
                    if !preedit.is_empty() || cursor.is_some() {
                        self.pending_events.push(PlatformEvent::Ime {
                            window,
                            event: ImeEvent::Preedit {
                                text: preedit,
                                cursor,
                            },
                        });
                    }
                }
            }
            _ => {}
        }
    }
}
