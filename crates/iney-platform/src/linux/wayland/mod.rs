//! Pure-Rust Wayland client speaking the native Unix wire protocol directly (zero `libwayland-client`).
//!
//! Implements: `wl_compositor`, `wl_shm`, `wl_seat`, `wl_data_device`, `xdg_shell`,
//! `zxdg_decoration_manager_v1`, `wp_viewporter`, `wp_fractional_scale_v1`,
//! `wp_cursor_shape_manager_v1`, `zwp_text_input_manager_v3`, `zwp_linux_dmabuf_v1`,
//! and `wp_presentation`.

mod clipboard;
mod events;

pub use clipboard::{ClipboardPoll, ClipboardRead, MAX_CLIPBOARD_BYTES, PendingClipboard};

use std::collections::{HashMap, HashSet};
use std::io;
use std::num::NonZeroU32;
use std::os::fd::RawFd;

use iney_math::{Point, Rect, Size};

use super::portal;
use super::shm::ShmBuffer;
use super::wire::{MsgBuilder, WL_DISPLAY_ID, WireConnection};
use super::xkb::XkbState;
use crate::{
    CursorShape, DecorationMode, PlatformBackend, PlatformEvent, RawSurfaceHandle,
    SystemPreferences, WindowConfig, WindowId,
};

// Linux evdev button codes (from <linux/input-event-codes.h>).
pub(super) const BTN_LEFT: u32 = 0x110;
pub(super) const BTN_RIGHT: u32 = 0x111;
pub(super) const BTN_MIDDLE: u32 = 0x112;
pub(super) const BTN_SIDE: u32 = 0x113;
pub(super) const BTN_EXTRA: u32 = 0x114;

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
    ShmBuffer(WindowId, u8),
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
    compositor: Option<NonZeroU32>,
    shm: Option<NonZeroU32>,
    seat: Option<NonZeroU32>,
    data_device_manager: Option<NonZeroU32>,
    xdg_wm_base: Option<NonZeroU32>,
    decoration_manager: Option<NonZeroU32>,
    viewporter: Option<NonZeroU32>,
    fractional_scale_manager: Option<NonZeroU32>,
    cursor_shape_manager: Option<NonZeroU32>,
    linux_dmabuf: Option<NonZeroU32>,
    presentation: Option<NonZeroU32>,
    text_input_manager: Option<NonZeroU32>,
}

const _: () = {
    assert!(size_of::<Globals>() == 48);
};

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
    decoration_id: Option<NonZeroU32>,
    viewport_id: Option<NonZeroU32>,
    last_viewport_dst: (i32, i32),
    fractional_scale_id: Option<NonZeroU32>,
    logical_size: Size,
    pending_size: Size,
    scale_factor: f32,
    decoration_mode: DecorationMode,
    transparent: bool,
    configured: bool,
    frame_callback_pending: bool,
    redraw_requested: bool,
    shm_slots: [Option<ShmSlot>; 3],
}

#[derive(Default)]
struct PendingIme {
    preedit_text: String,
    preedit_cursor: Option<(usize, usize)>,
    commit_text: Option<String>,
}

/// Active incoming OS drag-and-drop session over a Wayland surface (`wl_data_device` v1..v3).
#[derive(Debug, Clone)]
pub(super) struct DndOfferState {
    pub offer_id: u32,
    pub window: WindowId,
    pub serial: u32,
    pub position: Point,
    pub accepted_mime: Option<String>,
}

/// Pure-Rust Linux Wayland platform backend.
pub struct WaylandPlatform {
    conn: WireConnection,
    objects: HashMap<u32, ObjectKind>,
    globals: Globals,
    sync_done: HashSet<u32>,

    pointer_id: Option<NonZeroU32>,
    keyboard_id: Option<NonZeroU32>,
    touch_id: Option<NonZeroU32>,
    cursor_shape_device_id: Option<NonZeroU32>,
    data_device_id: Option<NonZeroU32>,
    text_input_id: Option<NonZeroU32>,

    windows: HashMap<WindowId, WaylandWindow>,
    surface_to_window: HashMap<u32, WindowId>,
    next_window_id: NonZeroU32,

    // Input & seat state
    pointer_focus: Option<WindowId>,
    pointer_pos: Point,
    pointer_enter_serial: u32,
    last_cursor: Option<(u32, CursorShape)>,
    last_input_serial: u32,
    keyboard_focus: Option<WindowId>,
    touch_focus: HashMap<i32, WindowId>,
    xkb: Option<XkbState>,
    key_repeat_rate: i32,
    key_repeat_delay_ms: i32,

    // Clipboard & OS Drag-and-Drop (`wl_data_device`) state
    data_device_manager_version: u32,
    active_selection_offer: Option<NonZeroU32>,
    offer_mimes: HashMap<u32, Vec<String>>,
    clipboard_source_id: Option<NonZeroU32>,
    clipboard_owned_text: Option<String>,
    dnd_offer: Option<DndOfferState>,

    // IME state
    ime_focus: Option<WindowId>,
    pending_ime: PendingIme,

    // External (Vulkan DMA-BUF) buffer busy tracking
    busy_buffers: HashSet<u32>,
    dmabuf_formats: HashSet<u32>,

    // Preferences & reusable wire event payload scratch (zero alloc per incoming event)
    preferences: SystemPreferences,
    pending_events: Vec<PlatformEvent>,
    event_payload_scratch: Vec<u8>,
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
            next_window_id: NonZeroU32::MIN,
            pointer_focus: None,
            pointer_pos: Point::ZERO,
            pointer_enter_serial: 0,
            last_cursor: None,
            last_input_serial: 0,
            keyboard_focus: None,
            touch_focus: HashMap::new(),
            xkb: XkbState::load(),
            key_repeat_rate: 25,
            key_repeat_delay_ms: 400,
            data_device_manager_version: 1,
            active_selection_offer: None,
            offer_mimes: HashMap::new(),
            clipboard_source_id: None,
            clipboard_owned_text: None,
            dnd_offer: None,
            ime_focus: None,
            pending_ime: PendingIme::default(),
            busy_buffers: HashSet::new(),
            dmabuf_formats: HashSet::new(),
            preferences: portal::query_system_preferences(),
            pending_events: Vec::new(),
            event_payload_scratch: Vec::with_capacity(64),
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
                let mut req = MsgBuilder::new(ddm_id.get(), 1); // get_data_device
                req.u32(dd_id).u32(seat_id.get()).finish();
                platform.conn.send_msg(&req);
                platform.data_device_id = NonZeroU32::new(dd_id);
            }
            if let Some(tim_id) = platform.globals.text_input_manager {
                let ti_id = platform.conn.alloc_id();
                platform.objects.insert(ti_id, ObjectKind::TextInput);
                let mut req = MsgBuilder::new(tim_id.get(), 1); // get_text_input
                req.u32(ti_id).u32(seat_id.get()).finish();
                platform.conn.send_msg(&req);
                platform.text_input_id = NonZeroU32::new(ti_id);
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

    /// Returns `(rate_per_sec, delay_ms)` advertised by `wl_keyboard::repeat_info`.
    pub fn key_repeat_info(&self) -> (i32, i32) {
        (self.key_repeat_rate, self.key_repeat_delay_ms)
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
        let dmabuf_global = self
            .globals
            .linux_dmabuf
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "compositor does not advertise zwp_linux_dmabuf_v1",
                )
            })?
            .get();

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
        let (surface_id, viewport_update, needs_frame_cb) = {
            let win = self
                .windows
                .get_mut(&window)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown Wayland window"))?;
            win.redraw_requested = false;
            let lw = win.logical_size.width.round().max(1.0) as i32;
            let lh = win.logical_size.height.round().max(1.0) as i32;
            let vp_update = win.viewport_id.and_then(|vp_id| {
                if win.last_viewport_dst == (lw, lh) {
                    None
                } else {
                    win.last_viewport_dst = (lw, lh);
                    Some((vp_id, lw, lh))
                }
            });
            let need_cb = !win.frame_callback_pending;
            win.frame_callback_pending = true;
            (win.surface_id, vp_update, need_cb)
        };

        if !matches!(
            self.objects.get(&buffer_id),
            Some(ObjectKind::ShmBuffer(..))
        ) {
            self.busy_buffers.insert(buffer_id);
        }

        if let Some((vp_id, logical_w, logical_h)) = viewport_update {
            self.conn
                .write_msg(vp_id.get(), 2) // wp_viewport::set_destination
                .i32(logical_w)
                .i32(logical_h)
                .finish();
        }

        self.conn
            .write_msg(surface_id, 1) // wl_surface::attach
            .u32(buffer_id)
            .i32(0)
            .i32(0)
            .finish();

        self.conn
            .write_msg(surface_id, 9) // wl_surface::damage_buffer
            .i32(0)
            .i32(0)
            .i32(physical_width as i32)
            .i32(physical_height as i32)
            .finish();

        if needs_frame_cb {
            let cb_id = self.conn.alloc_id();
            self.objects
                .insert(cb_id, ObjectKind::FrameCallback(window));
            self.conn
                .write_msg(surface_id, 3) // wl_surface::frame
                .u32(cb_id)
                .finish();
        }

        if let Some(pres_id) = self.globals.presentation {
            let fb_id = self.conn.alloc_id();
            self.objects
                .insert(fb_id, ObjectKind::PresentationFeedback(window));
            self.conn
                .write_msg(pres_id.get(), 1) // wp_presentation::feedback
                .u32(surface_id)
                .u32(fb_id)
                .finish();
        }

        self.conn
            .write_msg(surface_id, 6) // wl_surface::commit
            .finish();
        self.conn.flush()
    }

    /// Returns `true` if at least one of the window's triple-buffered `wl_shm` slots is free
    /// (either unallocated or already released by the compositor).
    pub fn has_free_shm_slot(&self, window: WindowId) -> bool {
        self.windows.get(&window).is_some_and(|win| {
            win.shm_slots
                .iter()
                .any(|s| s.as_ref().is_none_or(|slot| !slot.busy))
        })
    }

    /// Triple-buffered CPU software presentation via `wl_shm` (`memfd_create`).
    ///
    /// Returns `Ok(true)` when a frame was committed to the compositor, or `Ok(false)` when all
    /// three SHM buffers are still held by the compositor (so the caller must keep `dirty = true`
    /// and retry after `wl_buffer::release`).
    pub fn present_shm_rgba8(
        &mut self,
        window: WindowId,
        physical_width: u32,
        physical_height: u32,
        rgba: &[u8],
    ) -> io::Result<bool> {
        self.present_shm_with(window, physical_width, physical_height, |dst| {
            let src_px = rgba.as_chunks::<4>().0;
            let dst_px = dst.as_chunks_mut::<4>().0;
            for (d, s) in dst_px.iter_mut().zip(src_px.iter()) {
                *d = [s[2], s[1], s[0], s[3]];
            }
            Ok(())
        })
    }

    /// Triple-buffered `wl_shm` presentation that lets the caller write directly into the mapped
    /// BGRA8 (`WL_SHM_FORMAT_ARGB8888` / `XRGB8888`) buffer without intermediate allocations.
    ///
    /// Returns `Ok(true)` when a frame was committed, or `Ok(false)` when all three SHM slots are
    /// still held by the compositor (without invoking `fill_bgra` or clearing the caller's dirty
    /// flag).
    pub fn present_shm_with(
        &mut self,
        window: WindowId,
        physical_width: u32,
        physical_height: u32,
        fill_bgra: impl FnOnce(&mut [u8]) -> io::Result<()>,
    ) -> io::Result<bool> {
        let shm_id = self
            .globals
            .shm
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "compositor missing wl_shm"))?
            .get();
        let w = physical_width.max(1);
        let h = physical_height.max(1);

        let (transparent, slot_idx) = {
            let win = self
                .windows
                .get(&window)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unknown Wayland window"))?;
            let free_slot = win
                .shm_slots
                .iter()
                .position(|s| s.as_ref().is_none_or(|slot| !slot.busy));
            (win.transparent, free_slot)
        };
        let Some(slot_idx) = slot_idx else {
            // All triple-buffered SHM slots are still held by the compositor; report skipped so
            // the app loop keeps the window dirty until `wl_buffer::release` frees a slot.
            return Ok(false);
        };
        let format = if transparent {
            WL_SHM_FORMAT_ARGB8888
        } else {
            WL_SHM_FORMAT_XRGB8888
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
            fill_bgra(shm.bytes_mut())?;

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
            self.objects
                .insert(buf_id, ObjectKind::ShmBuffer(window, slot_idx as u8));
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
            fill_bgra(slot.shm.bytes_mut())?;
            slot.busy = true;
            slot.buffer_id
        };

        self.commit_buffer(window, buffer_id, w, h)?;
        Ok(true)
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
            let mut req = MsgBuilder::new(dec.get(), 0);
            req.finish();
            self.conn.send_msg(&req);
        }
        if let Some(fs) = win.fractional_scale_id {
            let mut req = MsgBuilder::new(fs.get(), 0);
            req.finish();
            self.conn.send_msg(&req);
        }
        if let Some(vp) = win.viewport_id {
            let mut req = MsgBuilder::new(vp.get(), 0);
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
            req.u32(seat_id.get())
                .u32(self.last_input_serial)
                .u32(edges)
                .finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    /// Enables or disables IME composition (`zwp_text_input_v3`) and updates the cursor anchor box.
    pub fn set_ime_state(&mut self, active: bool, cursor_rect: Option<Rect>) {
        let Some(ti_id) = self.text_input_id.map(NonZeroU32::get) else {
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
}

impl PlatformBackend for WaylandPlatform {
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        let compositor_id = self
            .globals
            .compositor
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "missing wl_compositor"))?
            .get();
        let xdg_wm_base_id = self
            .globals
            .xdg_wm_base
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "missing xdg_wm_base"))?
            .get();

        let window = WindowId(self.next_window_id);
        self.next_window_id = self
            .next_window_id
            .checked_add(1)
            .unwrap_or(NonZeroU32::MIN);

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

        // Set title, app_id, optional parent (`xdg_toplevel::set_parent`), and minimum size.
        if let Some(parent_id) = config.parent
            && let Some(parent_win) = self.windows.get(&parent_id)
        {
            let mut set_parent = MsgBuilder::new(xdg_toplevel_id, 1);
            set_parent.u32(parent_win.xdg_toplevel_id).finish();
            self.conn.send_msg(&set_parent);
        }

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
            let mut get_dec = MsgBuilder::new(dm_id.get(), 1);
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
            NonZeroU32::new(dec_id)
        } else {
            None
        };

        // Attach wp_viewport and wp_fractional_scale_v1 for crisp fractional DPI rendering.
        let viewport_id = self.globals.viewporter.and_then(|vp_mgr| {
            let vp = self.conn.alloc_id();
            self.objects.insert(vp, ObjectKind::Viewport(window));
            let mut req = MsgBuilder::new(vp_mgr.get(), 1);
            req.u32(vp).u32(surface_id).finish();
            self.conn.send_msg(&req);
            NonZeroU32::new(vp)
        });

        let fractional_scale_id = self.globals.fractional_scale_manager.and_then(|fs_mgr| {
            let fs = self.conn.alloc_id();
            self.objects.insert(fs, ObjectKind::FractionalScale(window));
            let mut req = MsgBuilder::new(fs_mgr.get(), 1);
            req.u32(fs).u32(surface_id).finish();
            self.conn.send_msg(&req);
            NonZeroU32::new(fs)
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
                last_viewport_dst: (0, 0),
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
                shm_slots: [None, None, None],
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
            let key = (self.pointer_enter_serial, shape);
            if self.last_cursor == Some(key) {
                return;
            }
            self.last_cursor = Some(key);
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
            let mut req = MsgBuilder::new(csd_id.get(), 1); // wp_cursor_shape_device_v1::set_shape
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
            req.u32(seat_id.get()).u32(self.last_input_serial).finish();
            self.conn.send_msg(&req);
            let _ = self.conn.flush();
        }
    }

    fn set_clipboard_text(&mut self, text: String) {
        self.set_clipboard_text_impl(text);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard_text_impl()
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
