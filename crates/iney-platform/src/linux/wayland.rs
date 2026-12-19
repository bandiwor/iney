//! Pure-Rust Wayland client backend implementing `PlatformBackend` with zero `libwayland-client`
//! dependency. Supports modern desktop protocols (`xdg-shell`, `xdg-decoration`, `viewporter`,
//! `fractional-scale-v1`, `cursor-shape-v1`, `text-input-v3`, `linux-dmabuf-v1`, `presentation-time`).

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use iney_math::{Point, Rect, Size};

use super::portal;
use super::shm::ShmBuffer;
use super::wire::{MsgBuilder, WL_DISPLAY_ID, WireConnection};
use super::xkb::XkbState;
use crate::{
    CursorShape, DecorationMode, ImeEvent, MouseButton, PlatformBackend, PlatformEvent,
    RawSurfaceHandle, SystemPreferences, TouchPhase, WindowConfig, WindowId,
};

// Linux evdev button codes (from <linux/input-event-codes.h>).
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
const BTN_SIDE: u32 = 0x113;
const BTN_EXTRA: u32 = 0x114;

/// `WL_SHM_FORMAT_ARGB8888` (premultiplied or alpha-enabled 32-bit BGRA little-endian).
pub const WL_SHM_FORMAT_ARGB8888: u32 = 0;
/// `WL_SHM_FORMAT_XRGB8888` (opaque 32-bit BGRX little-endian).
pub const WL_SHM_FORMAT_XRGB8888: u32 = 1;

/// `DRM_FORMAT_ARGB8888` (`fourcc('A','R','2','4')`) for `zwp_linux_dmabuf_v1`.
pub const DRM_FORMAT_ARGB8888: u32 = 0x3432_5241;
/// `DRM_FORMAT_XRGB8888` (`fourcc('X','R','2','4')`) for `zwp_linux_dmabuf_v1`.
pub const DRM_FORMAT_XRGB8888: u32 = 0x3432_5258;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObjectKind {
    Display,
    Registry,
    SyncCallback,
    FrameCallback(WindowId),
    PresentationFeedback(WindowId),
    Compositor,
    Shm,
    ShmPool,
    Buffer,
    Surface(WindowId),
    Seat,
    Pointer,
    Keyboard,
    Touch,
    DataDeviceManager,
    DataDevice,
    DataOffer,
    DataSource,
    XdgWmBase,
    XdgSurface(WindowId),
    XdgToplevel(WindowId),
    DecorationManager,
    ToplevelDecoration(WindowId),
    Viewporter,
    Viewport(WindowId),
    FractionalScaleManager,
    FractionalScale(WindowId),
    CursorShapeManager,
    CursorShapeDevice,
    LinuxDmabuf,
    LinuxBufferParams,
    Presentation,
    TextInputManager,
    TextInput,
}

#[derive(Debug, Default)]
struct Globals {
    compositor: Option<u32>,
    shm: Option<u32>,
    seat: Option<u32>,
    data_device_manager: Option<u32>,
    xdg_wm_base: Option<u32>,
    decoration_manager: Option<u32>,
    viewporter: Option<u32>,
    fractional_scale_manager: Option<u32>,
    cursor_shape_manager: Option<u32>,
    linux_dmabuf: Option<u32>,
    presentation: Option<u32>,
    text_input_manager: Option<u32>,
}

struct ShmSlot {
    shm: ShmBuffer,
    pool_id: u32,
    buffer_id: u32,
    busy: bool,
}

struct WaylandWindow {
    surface_id: u32,
    xdg_surface_id: u32,
    xdg_toplevel_id: u32,
    decoration_id: Option<u32>,
    viewport_id: Option<u32>,
    fractional_scale_id: Option<u32>,
    logical_size: Size,
    pending_size: Size,
    scale_factor: f32,
    decoration_mode: DecorationMode,
    transparent: bool,
    configured: bool,
    frame_callback_pending: bool,
    redraw_requested: bool,
    shm_slots: [Option<ShmSlot>; 2],
}

#[derive(Default)]
struct PendingIme {
    preedit_text: String,
    preedit_cursor: Option<(usize, usize)>,
    commit_text: Option<String>,
}

/// Pure-Rust Linux Wayland platform backend.
pub struct WaylandPlatform {
    conn: WireConnection,
    objects: HashMap<u32, ObjectKind>,
    globals: Globals,
    sync_done: HashSet<u32>,

    pointer_id: Option<u32>,
    keyboard_id: Option<u32>,
    touch_id: Option<u32>,
    cursor_shape_device_id: Option<u32>,
    data_device_id: Option<u32>,
    text_input_id: Option<u32>,

    windows: HashMap<WindowId, WaylandWindow>,
    surface_to_window: HashMap<u32, WindowId>,
    next_window_id: u64,

    // Input & seat state
    pointer_focus: Option<WindowId>,
    pointer_pos: Point,
    pointer_enter_serial: u32,
    last_input_serial: u32,
    keyboard_focus: Option<WindowId>,
    touch_focus: HashMap<i32, WindowId>,
    xkb: Option<XkbState>,

    // Clipboard state
    active_selection_offer: Option<u32>,
    offer_mimes: HashMap<u32, Vec<String>>,
    clipboard_source_id: Option<u32>,
    clipboard_owned_text: Option<String>,

    // IME state
    ime_focus: Option<WindowId>,
    pending_ime: PendingIme,

    // External (Vulkan DMA-BUF) buffer busy tracking
    busy_buffers: HashSet<u32>,
    dmabuf_formats: HashSet<u32>,

    // Preferences
    preferences: SystemPreferences,
    pending_events: Vec<PlatformEvent>,
}

impl std::fmt::Debug for WaylandPlatform {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaylandPlatform")
            .field("fd", &self.conn.raw_fd())
            .field("windows", &self.windows.len())
            .field("dmabuf_supported", &self.supports_dmabuf())
            .finish_non_exhaustive()
    }
}

impl WaylandPlatform {
    /// Connects to the active Wayland compositor, discovers modern globals, and queries XDG Portal.
    pub fn connect() -> io::Result<Self> {
        let conn = WireConnection::connect()?;
        let mut platform = Self {
            conn,
            objects: HashMap::new(),
            globals: Globals::default(),
            sync_done: HashSet::new(),
            pointer_id: None,
            keyboard_id: None,
            touch_id: None,
            cursor_shape_device_id: None,
            data_device_id: None,
            text_input_id: None,
            windows: HashMap::new(),
            surface_to_window: HashMap::new(),
            next_window_id: 1,
            pointer_focus: None,
            pointer_pos: Point::ZERO,
            pointer_enter_serial: 0,
            last_input_serial: 0,
            keyboard_focus: None,
            touch_focus: HashMap::new(),
            xkb: XkbState::load(),
            active_selection_offer: None,
            offer_mimes: HashMap::new(),
            clipboard_source_id: None,
            clipboard_owned_text: None,
            ime_focus: None,
            pending_ime: PendingIme::default(),
            busy_buffers: HashSet::new(),
            dmabuf_formats: HashSet::new(),
            preferences: portal::query_system_preferences(),
            pending_events: Vec::new(),
        };
        platform.objects.insert(WL_DISPLAY_ID, ObjectKind::Display);

        // Request registry and perform an initial sync roundtrip so all globals are bound.
        let reg_id = platform.conn.alloc_id();
        platform.objects.insert(reg_id, ObjectKind::Registry);
        let mut msg = MsgBuilder::new(WL_DISPLAY_ID, 1); // wl_display::get_registry
        msg.u32(reg_id).finish();
        platform.conn.send_msg(&msg);

        platform.roundtrip()?;
        // Second roundtrip completes seat capability & dmabuf format advertisements.
        platform.roundtrip()?;

        if platform.globals.compositor.is_none() || platform.globals.xdg_wm_base.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "compositor is missing required wl_compositor or xdg_wm_base",
            ));
        }

        // Bind data device and text input once seat is bound.
        if let Some(seat_id) = platform.globals.seat {
            if let Some(ddm_id) = platform.globals.data_device_manager {
                let dd_id = platform.conn.alloc_id();
                platform.objects.insert(dd_id, ObjectKind::DataDevice);
                let mut req = MsgBuilder::new(ddm_id, 1); // get_data_device
                req.u32(dd_id).u32(seat_id).finish();
                platform.conn.send_msg(&req);
                platform.data_device_id = Some(dd_id);
            }
            if let Some(tim_id) = platform.globals.text_input_manager {
                let ti_id = platform.conn.alloc_id();
                platform.objects.insert(ti_id, ObjectKind::TextInput);
                let mut req = MsgBuilder::new(tim_id, 1); // get_text_input
                req.u32(ti_id).u32(seat_id).finish();
                platform.conn.send_msg(&req);
                platform.text_input_id = Some(ti_id);
            }
            platform.conn.flush()?;
        }

        Ok(platform)
    }

    /// Raw Wayland Unix socket descriptor for registration in `iney_runtime::Reactor`.
    pub fn wayland_fd(&self) -> RawFd {
        self.conn.raw_fd()
    }

    /// Returns `true` if the compositor advertised `zwp_linux_dmabuf_v1` for zero-copy Vulkan surfaces.
    pub fn supports_dmabuf(&self) -> bool {
        self.globals.linux_dmabuf.is_some()
    }

    /// Returns `true` if `wp_fractional_scale_manager_v1` is supported by the compositor.
    pub fn supports_fractional_scale(&self) -> bool {
        self.globals.fractional_scale_manager.is_some()
    }

    /// Returns `true` if `wp_cursor_shape_manager_v1` is supported by the compositor.
    pub fn supports_cursor_shape(&self) -> bool {
        self.globals.cursor_shape_manager.is_some()
    }

    /// Returns `true` if the compositor has sent the initial `xdg_surface::configure` for `window`.
    pub fn is_window_configured(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|w| w.configured)
    }

    /// Returns `true` when the compositor's `wl_surface::frame` vsync gate is open for a new frame.
    pub fn is_frame_ready(&self, window: WindowId) -> bool {
        self.windows
            .get(&window)
            .is_some_and(|w| w.configured && !w.frame_callback_pending)
    }

    /// Current logical size and fractional DPI scale factor of `window`.
    pub fn window_metrics(&self, window: WindowId) -> Option<(Size, f32)> {
        self.windows
            .get(&window)
            .map(|w| (w.logical_size, w.scale_factor))
    }

    /// Synchronous Wayland `wl_display::sync` roundtrip.
    pub fn roundtrip(&mut self) -> io::Result<()> {
        let cb_id = self.conn.alloc_id();
        self.objects.insert(cb_id, ObjectKind::SyncCallback);
        let mut msg = MsgBuilder::new(WL_DISPLAY_ID, 0); // wl_display::sync
        msg.u32(cb_id).finish();
        self.conn.send_msg(&msg);
        self.conn.flush()?;

        while !self.sync_done.remove(&cb_id) {
            self.conn.read_blocking(2000)?;
            self.process_buffered_events()?;
            self.conn.flush()?;
        }
        Ok(())
    }

    /// Reads all currently queued Wayland events without blocking and drains them into `out`.
    pub fn dispatch_events(&mut self, out: &mut Vec<PlatformEvent>) -> io::Result<()> {
        let _ = self.conn.read_available()?;
        self.process_buffered_events()?;
        self.conn.flush()?;
        out.append(&mut self.pending_events);
        Ok(())
    }

    /// Flushes any pending outgoing Wayland requests.
    pub fn flush(&mut self) -> io::Result<()> {
        self.conn.flush()
    }

    /// Creates a zero-copy `wl_buffer` backed by a Vulkan-exported DMA-BUF file descriptor.
    #[allow(clippy::too_many_arguments)]
    pub fn create_dmabuf_buffer(
        &mut self,
        width: u32,
        height: u32,
        drm_format: u32,
        dmabuf_fd: RawFd,
        offset: u32,
        stride: u32,
        modifier: u64,
    ) -> io::Result<u32> {
        let dmabuf_global = self.globals.linux_dmabuf.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "compositor does not advertise zwp_linux_dmabuf_v1",
            )
        })?;

        let params_id = self.conn.alloc_id();
        self.objects
            .insert(params_id, ObjectKind::LinuxBufferParams);
        let mut create_params = MsgBuilder::new(dmabuf_global, 1); // create_params
        create_params.u32(params_id).finish();
        self.conn.send_msg(&create_params);

        let mod_hi = (modifier >> 32) as u32;
        let mod_lo = (modifier & 0xFFFF_FFFF) as u32;
        let mut add = MsgBuilder::new(params_id, 1); // add
        add.fd(dmabuf_fd)
            .u32(0) // plane_idx
            .u32(offset)
            .u32(stride)
            .u32(mod_hi)
            .u32(mod_lo)
            .finish();
        self.conn.send_msg(&add);

        let buffer_id = self.conn.alloc_id();
        self.objects.insert(buffer_id, ObjectKind::Buffer);
        let mut create_immed = MsgBuilder::new(params_id, 3); // create_immed
        create_immed
            .u32(buffer_id)
            .i32(width as i32)
            .i32(height as i32)
            .u32(drm_format)
            .u32(0) // flags
            .finish();
        self.conn.send_msg(&create_immed);

        let mut destroy_params = MsgBuilder::new(params_id, 0); // destroy
        destroy_params.finish();
        self.conn.send_msg(&destroy_params);
        self.conn.flush()?;

        Ok(buffer_id)
    }

    /// Destroys a `wl_buffer` previously created via `create_dmabuf_buffer`.
    pub fn destroy_wl_buffer(&mut self, buffer_id: u32) {
        self.busy_buffers.remove(&buffer_id);
        let mut req = MsgBuilder::new(buffer_id, 0); // wl_buffer::destroy
        req.finish();
        self.conn.send_msg(&req);
    }

    /// Returns `true` while the compositor still holds `buffer_id` (until `wl_buffer::release`).
    pub fn is_buffer_busy(&self, buffer_id: u32) -> bool {
        self.busy_buffers.contains(&buffer_id)
    }

    /// Attaches a `wl_buffer` (DMA-BUF or SHM) to `window`, sets viewport destination for crisp
    /// fractional scaling, requests the next frame callback, and commits the surface.
    pub fn commit_buffer(
        &mut self,
        window: WindowId,
        buffer_id: u32,
        physical_width: u32,
        physical_height: u32,
    ) -> io::Result<()> {
        let (surface_id, viewport_id, logical_w, logical_h, needs_frame_cb) = {
            let win = self
                .windows
                .get_mut(&window)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown Wayland window"))?;
            win.redraw_requested = false;
            let lw = win.logical_size.width.round().max(1.0) as i32;
            let lh = win.logical_size.height.round().max(1.0) as i32;
            let need_cb = !win.frame_callback_pending;
            win.frame_callback_pending = true;
            (win.surface_id, win.viewport_id, lw, lh, need_cb)
        };

        self.busy_buffers.insert(buffer_id);

        if let Some(vp_id) = viewport_id {
            let mut set_dst = MsgBuilder::new(vp_id, 2); // wp_viewport::set_destination
            set_dst.i32(logical_w).i32(logical_h).finish();
            self.conn.send_msg(&set_dst);
        }

        let mut attach = MsgBuilder::new(surface_id, 1); // wl_surface::attach
        attach.u32(buffer_id).i32(0).i32(0).finish();
        self.conn.send_msg(&attach);

        let mut damage = MsgBuilder::new(surface_id, 9); // wl_surface::damage_buffer
        damage
            .i32(0)
            .i32(0)
            .i32(physical_width as i32)
            .i32(physical_height as i32)
            .finish();
        self.conn.send_msg(&damage);

        if needs_frame_cb {
            let cb_id = self.conn.alloc_id();
            self.objects
                .insert(cb_id, ObjectKind::FrameCallback(window));
            let mut frame = MsgBuilder::new(surface_id, 3); // wl_surface::frame
            frame.u32(cb_id).finish();
            self.conn.send_msg(&frame);
        }

        if let Some(pres_id) = self.globals.presentation {
            let fb_id = self.conn.alloc_id();
            self.objects
                .insert(fb_id, ObjectKind::PresentationFeedback(window));
            let mut fb = MsgBuilder::new(pres_id, 1); // wp_presentation::feedback
            fb.u32(surface_id).u32(fb_id).finish();
            self.conn.send_msg(&fb);
        }

        let mut commit = MsgBuilder::new(surface_id, 6); // wl_surface::commit
        commit.finish();
        self.conn.send_msg(&commit);
        self.conn.flush()
    }

    /// Double-buffered CPU software presentation via `wl_shm` (`memfd_create`).
    pub fn present_shm_rgba8(
        &mut self,
        window: WindowId,
        physical_width: u32,
        physical_height: u32,
        rgba: &[u8],
    ) -> io::Result<()> {
        let shm_id = self.globals.shm.ok_or_else(|| {
            io::Error::new(io::ErrorKind::Unsupported, "compositor missing wl_shm")
        })?;
        let w = physical_width.max(1);
        let h = physical_height.max(1);

        let transparent = self.windows.get(&window).is_some_and(|win| win.transparent);
        let format = if transparent {
            WL_SHM_FORMAT_ARGB8888
        } else {
            WL_SHM_FORMAT_XRGB8888
        };

        // Pick a non-busy slot (or slot 0 if both busy) and reallocate if resized.
        let slot_idx = {
            let win = self
                .windows
                .get(&window)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown Wayland window"))?;
            usize::from(win.shm_slots[0].as_ref().is_some_and(|s| s.busy))
        };

        let needs_alloc = self.windows.get(&window).is_none_or(|win| {
            win.shm_slots[slot_idx]
                .as_ref()
                .is_none_or(|s| s.shm.width != w || s.shm.height != h)
        });

        let buffer_id = if needs_alloc {
            if let Some(old) = self
                .windows
                .get_mut(&window)
                .and_then(|win| win.shm_slots[slot_idx].take())
            {
                let mut dbuf = MsgBuilder::new(old.buffer_id, 0);
                dbuf.finish();
                self.conn.send_msg(&dbuf);
                let mut dpool = MsgBuilder::new(old.pool_id, 1);
                dpool.finish();
                self.conn.send_msg(&dpool);
            }

            let mut shm = ShmBuffer::new(w, h)?;
            shm.write_rgba8(rgba);

            let pool_id = self.conn.alloc_id();
            self.objects.insert(pool_id, ObjectKind::ShmPool);
            let mut create_pool = MsgBuilder::new(shm_id, 0); // wl_shm::create_pool
            create_pool
                .u32(pool_id)
                .fd(shm.raw_fd())
                .i32(shm.byte_len() as i32)
                .finish();
            self.conn.send_msg(&create_pool);

            let buf_id = self.conn.alloc_id();
            self.objects.insert(buf_id, ObjectKind::Buffer);
            let mut create_buf = MsgBuilder::new(pool_id, 0); // wl_shm_pool::create_buffer
            create_buf
                .u32(buf_id)
                .i32(0)
                .i32(w as i32)
                .i32(h as i32)
                .i32(shm.stride as i32)
                .u32(format)
                .finish();
            self.conn.send_msg(&create_buf);

            if let Some(win) = self.windows.get_mut(&window) {
                win.shm_slots[slot_idx] = Some(ShmSlot {
                    shm,
                    pool_id,
                    buffer_id: buf_id,
                    busy: true,
                });
            }
            buf_id
        } else {
            let win = self
                .windows
                .get_mut(&window)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown window"))?;
            let slot = win.shm_slots[slot_idx].as_mut().expect("allocated slot");
            slot.shm.write_rgba8(rgba);
            slot.busy = true;
            slot.buffer_id
        };

        self.commit_buffer(window, buffer_id, w, h)
    }

    /// Toggles maximized state on `window`.
    pub fn set_maximized(&mut self, window: WindowId, maximized: bool) {
        if let Some(win) = self.windows.get(&window) {
            let opcode = if maximized { 9 } else { 10 }; // set_maximized / unset_maximized
            let mut req = MsgBuilder::new(win.xdg_toplevel_id, opcode);
            req.finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    /// Minimizes `window`.
    pub fn set_minimized(&mut self, window: WindowId) {
        if let Some(win) = self.windows.get(&window) {
            let mut req = MsgBuilder::new(win.xdg_toplevel_id, 13); // set_minimized
            req.finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    /// Destroys a window and releases its Wayland surfaces, decorations, and SHM pools.
    pub fn destroy_window(&mut self, window: WindowId) {
        let Some(win) = self.windows.remove(&window) else {
            return;
        };
        self.surface_to_window.remove(&win.surface_id);
        for slot in win.shm_slots.into_iter().flatten() {
            let mut dbuf = MsgBuilder::new(slot.buffer_id, 0);
            dbuf.finish();
            self.conn.send_msg(&dbuf);
            let mut dpool = MsgBuilder::new(slot.pool_id, 1);
            dpool.finish();
            self.conn.send_msg(&dpool);
        }
        if let Some(dec) = win.decoration_id {
            let mut req = MsgBuilder::new(dec, 0);
            req.finish();
            self.conn.send_msg(&req);
        }
        if let Some(fs) = win.fractional_scale_id {
            let mut req = MsgBuilder::new(fs, 0);
            req.finish();
            self.conn.send_msg(&req);
        }
        if let Some(vp) = win.viewport_id {
            let mut req = MsgBuilder::new(vp, 0);
            req.finish();
            self.conn.send_msg(&req);
        }
        let mut dtop = MsgBuilder::new(win.xdg_toplevel_id, 0);
        dtop.finish();
        self.conn.send_msg(&dtop);
        let mut dxdg = MsgBuilder::new(win.xdg_surface_id, 0);
        dxdg.finish();
        self.conn.send_msg(&dxdg);
        let mut dsurf = MsgBuilder::new(win.surface_id, 0);
        dsurf.finish();
        self.conn.send_msg(&dsurf);
        let _ = self.conn.flush();
    }

    /// Initiates interactive edge resize (for CSD window borders).
    pub fn start_window_resize(&mut self, window: WindowId, edges: u32) {
        if let (Some(win), Some(seat_id)) = (self.windows.get(&window), self.globals.seat) {
            let mut req = MsgBuilder::new(win.xdg_toplevel_id, 6); // xdg_toplevel::resize
            req.u32(seat_id)
                .u32(self.last_input_serial)
                .u32(edges)
                .finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    /// Enables or disables IME composition (`zwp_text_input_v3`) and updates the cursor anchor box.
    pub fn set_ime_state(&mut self, active: bool, cursor_rect: Option<Rect>) {
        let Some(ti_id) = self.text_input_id else {
            return;
        };
        if active {
            let mut enable = MsgBuilder::new(ti_id, 1); // enable
            enable.finish();
            self.conn.send_msg(&enable);
            if let Some(rect) = cursor_rect {
                let mut cur = MsgBuilder::new(ti_id, 6); // set_cursor_rectangle
                cur.i32(rect.x().round() as i32)
                    .i32(rect.y().round() as i32)
                    .i32(rect.width().round().max(1.0) as i32)
                    .i32(rect.height().round().max(1.0) as i32)
                    .finish();
                self.conn.send_msg(&cur);
            }
        } else {
            let mut disable = MsgBuilder::new(ti_id, 2); // disable
            disable.finish();
            self.conn.send_msg(&disable);
        }
        let mut commit = MsgBuilder::new(ti_id, 7); // commit
        commit.finish();
        self.conn.send_msg(&commit);
        let _ = self.conn.flush();
    }

    fn process_buffered_events(&mut self) -> io::Result<()> {
        while let Some(ev) = self.conn.next_event() {
            let Some(kind) = self.objects.get(&ev.object_id).copied() else {
                continue;
            };
            self.handle_event(ev.object_id, kind, ev.opcode, &ev.payload)?;
        }
        Ok(())
    }

    fn handle_event(
        &mut self,
        obj_id: u32,
        kind: ObjectKind,
        opcode: u16,
        payload: &[u8],
    ) -> io::Result<()> {
        let mut r = super::wire::MsgReader::from_slice(payload);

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
                    for win in self.windows.values_mut() {
                        for slot in win.shm_slots.iter_mut().flatten() {
                            if slot.buffer_id == obj_id {
                                slot.busy = false;
                            }
                        }
                    }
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
                5 => {
                    // selection(offer_id)
                    let offer_id = r.u32().unwrap_or(0);
                    self.active_selection_offer = if offer_id == 0 { None } else { Some(offer_id) };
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
                } else if opcode == 2 && self.clipboard_source_id == Some(obj_id) {
                    // cancelled
                    self.clipboard_source_id = None;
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

        match kind {
            ObjectKind::Compositor => self.globals.compositor = Some(id),
            ObjectKind::Shm => self.globals.shm = Some(id),
            ObjectKind::Seat => self.globals.seat = Some(id),
            ObjectKind::DataDeviceManager => self.globals.data_device_manager = Some(id),
            ObjectKind::XdgWmBase => self.globals.xdg_wm_base = Some(id),
            ObjectKind::DecorationManager => self.globals.decoration_manager = Some(id),
            ObjectKind::Viewporter => self.globals.viewporter = Some(id),
            ObjectKind::FractionalScaleManager => self.globals.fractional_scale_manager = Some(id),
            ObjectKind::CursorShapeManager => self.globals.cursor_shape_manager = Some(id),
            ObjectKind::LinuxDmabuf => self.globals.linux_dmabuf = Some(id),
            ObjectKind::Presentation => self.globals.presentation = Some(id),
            ObjectKind::TextInputManager => self.globals.text_input_manager = Some(id),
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
            self.pointer_id = Some(pid);

            if let Some(csm_id) = self.globals.cursor_shape_manager {
                let csd_id = self.conn.alloc_id();
                self.objects.insert(csd_id, ObjectKind::CursorShapeDevice);
                let mut creq = MsgBuilder::new(csm_id, 1); // get_pointer
                creq.u32(csd_id).u32(pid).finish();
                self.conn.send_msg(&creq);
                self.cursor_shape_device_id = Some(csd_id);
            }
        }
        if (caps & 2) != 0 && self.keyboard_id.is_none() {
            let kid = self.conn.alloc_id();
            self.objects.insert(kid, ObjectKind::Keyboard);
            let mut req = MsgBuilder::new(seat_id, 1); // get_keyboard
            req.u32(kid).finish();
            self.conn.send_msg(&req);
            self.keyboard_id = Some(kid);
        }
        if (caps & 4) != 0 && self.touch_id.is_none() {
            let tid = self.conn.alloc_id();
            self.objects.insert(tid, ObjectKind::Touch);
            let mut req = MsgBuilder::new(seat_id, 2); // get_touch
            req.u32(tid).finish();
            self.conn.send_msg(&req);
            self.touch_id = Some(tid);
        }
    }

    fn handle_pointer_event(&mut self, opcode: u16, r: &mut super::wire::MsgReader<'_>) {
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

    fn handle_keyboard_event(&mut self, opcode: u16, r: &mut super::wire::MsgReader<'_>) {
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
                        let (k, t) = xkb.translate_key(evdev_key);
                        (k, if pressed { t } else { None }, xkb.modifiers())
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
                }
            }
            _ => {}
        }
    }

    fn handle_touch_event(&mut self, opcode: u16, r: &mut super::wire::MsgReader<'_>) {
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

    fn handle_text_input_event(&mut self, opcode: u16, r: &mut super::wire::MsgReader<'_>) {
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

impl PlatformBackend for WaylandPlatform {
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        let compositor_id = self
            .globals
            .compositor
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "missing wl_compositor"))?;
        let xdg_wm_base_id = self
            .globals
            .xdg_wm_base
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "missing xdg_wm_base"))?;

        let window = WindowId(self.next_window_id);
        self.next_window_id += 1;

        let surface_id = self.conn.alloc_id();
        self.objects.insert(surface_id, ObjectKind::Surface(window));
        self.surface_to_window.insert(surface_id, window);
        let mut create_surf = MsgBuilder::new(compositor_id, 0);
        create_surf.u32(surface_id).finish();
        self.conn.send_msg(&create_surf);

        let xdg_surface_id = self.conn.alloc_id();
        self.objects
            .insert(xdg_surface_id, ObjectKind::XdgSurface(window));
        let mut get_xdg = MsgBuilder::new(xdg_wm_base_id, 2);
        get_xdg.u32(xdg_surface_id).u32(surface_id).finish();
        self.conn.send_msg(&get_xdg);

        let xdg_toplevel_id = self.conn.alloc_id();
        self.objects
            .insert(xdg_toplevel_id, ObjectKind::XdgToplevel(window));
        let mut get_top = MsgBuilder::new(xdg_surface_id, 1);
        get_top.u32(xdg_toplevel_id).finish();
        self.conn.send_msg(&get_top);

        // Set title, app_id, and minimum size.
        let mut set_title = MsgBuilder::new(xdg_toplevel_id, 2);
        set_title.string(&config.title).finish();
        self.conn.send_msg(&set_title);

        let mut set_app_id = MsgBuilder::new(xdg_toplevel_id, 3);
        set_app_id.string(&config.app_id).finish();
        self.conn.send_msg(&set_app_id);

        if let Some(min) = config.min_size {
            let mut set_min = MsgBuilder::new(xdg_toplevel_id, 8);
            set_min
                .i32(min.width.round() as i32)
                .i32(min.height.round() as i32)
                .finish();
            self.conn.send_msg(&set_min);
        }

        // Negotiate CSD/SSD with xdg-decoration if supported.
        let decoration_id = if let Some(dm_id) = self.globals.decoration_manager {
            let dec_id = self.conn.alloc_id();
            self.objects
                .insert(dec_id, ObjectKind::ToplevelDecoration(window));
            let mut get_dec = MsgBuilder::new(dm_id, 1);
            get_dec.u32(dec_id).u32(xdg_toplevel_id).finish();
            self.conn.send_msg(&get_dec);

            let desired_mode = if config.prefer_client_decorations {
                1_u32 // client_side
            } else {
                2_u32 // server_side
            };
            let mut set_mode = MsgBuilder::new(dec_id, 1);
            set_mode.u32(desired_mode).finish();
            self.conn.send_msg(&set_mode);
            Some(dec_id)
        } else {
            None
        };

        // Attach wp_viewport and wp_fractional_scale_v1 for crisp fractional DPI rendering.
        let viewport_id = self.globals.viewporter.map(|vp_mgr| {
            let vp = self.conn.alloc_id();
            self.objects.insert(vp, ObjectKind::Viewport(window));
            let mut req = MsgBuilder::new(vp_mgr, 1);
            req.u32(vp).u32(surface_id).finish();
            self.conn.send_msg(&req);
            vp
        });

        let fractional_scale_id = self.globals.fractional_scale_manager.map(|fs_mgr| {
            let fs = self.conn.alloc_id();
            self.objects.insert(fs, ObjectKind::FractionalScale(window));
            let mut req = MsgBuilder::new(fs_mgr, 1);
            req.u32(fs).u32(surface_id).finish();
            self.conn.send_msg(&req);
            fs
        });

        // Initial empty commit triggers compositor's xdg_surface::configure.
        let mut commit = MsgBuilder::new(surface_id, 6);
        commit.finish();
        self.conn.send_msg(&commit);
        self.conn.flush()?;

        self.windows.insert(
            window,
            WaylandWindow {
                surface_id,
                xdg_surface_id,
                xdg_toplevel_id,
                decoration_id,
                viewport_id,
                fractional_scale_id,
                logical_size: config.size,
                pending_size: config.size,
                scale_factor: 1.0,
                decoration_mode: if config.prefer_client_decorations {
                    DecorationMode::ClientSide
                } else {
                    DecorationMode::ServerSide
                },
                transparent: config.transparent,
                configured: false,
                frame_callback_pending: false,
                redraw_requested: true,
                shm_slots: [None, None],
            },
        );

        Ok(window)
    }

    fn set_title(&mut self, window: WindowId, title: &str) {
        if let Some(win) = self.windows.get(&window) {
            let mut req = MsgBuilder::new(win.xdg_toplevel_id, 2);
            req.string(title).finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    fn set_cursor(&mut self, _window: WindowId, shape: CursorShape) {
        if let Some(csd_id) = self.cursor_shape_device_id {
            let code = match shape {
                CursorShape::Default => 1,
                CursorShape::Pointer => 4,
                CursorShape::Wait => 6,
                CursorShape::Text => 9,
                CursorShape::Move => 13,
                CursorShape::NotAllowed => 15,
                CursorShape::Grab => 16,
                CursorShape::Grabbing => 17,
                CursorShape::EwResize => 26,
                CursorShape::NsResize => 27,
                CursorShape::NeswResize => 28,
                CursorShape::NwseResize => 29,
            };
            let mut req = MsgBuilder::new(csd_id, 1); // wp_cursor_shape_device_v1::set_shape
            req.u32(self.pointer_enter_serial).u32(code).finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    fn request_redraw(&mut self, window: WindowId) {
        if let Some(win) = self.windows.get_mut(&window) {
            win.redraw_requested = true;
            if !win.frame_callback_pending && win.configured {
                self.pending_events.push(PlatformEvent::RedrawRequested {
                    window,
                    present_time_ns: 0,
                });
            }
        }
    }

    fn start_window_drag(&mut self, window: WindowId) {
        if let (Some(win), Some(seat_id)) = (self.windows.get(&window), self.globals.seat) {
            let mut req = MsgBuilder::new(win.xdg_toplevel_id, 5); // xdg_toplevel::move
            req.u32(seat_id).u32(self.last_input_serial).finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    fn set_clipboard_text(&mut self, text: String) {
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

    fn clipboard_text(&mut self) -> Option<String> {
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

    fn preferences(&self) -> SystemPreferences {
        self.preferences
    }

    fn surface_handle(&self, window: WindowId) -> Option<RawSurfaceHandle> {
        self.windows
            .get(&window)
            .map(|win| RawSurfaceHandle::WaylandWire {
                surface_id: win.surface_id,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_wayland_compositor_connect_and_globals() {
        if std::env::var("WAYLAND_DISPLAY").is_err() && std::env::var("WAYLAND_SOCKET").is_err() {
            return; // gracefully skip on headless CI
        }
        let platform = WaylandPlatform::connect().expect("connect to live Wayland compositor");
        assert!(platform.wayland_fd() >= 0);
        // Modern desktop compositors always expose wl_compositor + xdg_wm_base (checked in connect()).
        let _ = platform.supports_dmabuf();
        let _ = platform.supports_fractional_scale();
        let _ = platform.supports_cursor_shape();
    }
}
