//! Win32 window creation, management, GDI software presentation, and [`PlatformBackend`] impl
//! for [`Win32Platform`].

use std::cell::Cell;
use std::ffi::c_void;
use std::io;
use std::num::NonZeroU32;
use std::ptr;
use std::rc::Rc;

use iney_math::{Rect, Size};

use super::backend::{Win32Platform, WindowEntry, WindowUserData, last_os_error};
use crate::windows::clipboard::{get_clipboard_text, set_clipboard_text};
use crate::windows::ime::set_ime_anchor;
use crate::windows::keys::{
    USER_DEFAULT_SCREEN_DPI, Utf16SurrogateDecoder, dpi_to_scale, edges_to_wmsz, to_wide_null,
};
use crate::windows::prefs::apply_dwm_chrome;
use crate::windows::sys::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CW_USEDEFAULT, CreateWindowExW, DIB_RGB_COLORS, DWORD,
    DestroyWindow, DragAcceptFiles, EnableWindow, GetClientRect, GetDC, HTCAPTION, HWND,
    InvalidateRect, RECT, ReleaseCapture, ReleaseDC, SC_SIZE, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE,
    SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW,
    SetCursor, SetDIBitsToDevice, SetForegroundWindow, SetWindowPos, SetWindowTextW, ShowWindow,
    UpdateWindow, WM_NCLBUTTONDOWN, WM_SYSCOMMAND, WPARAM, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW,
    adjust_window_rect_for_dpi, get_dpi_for_window,
};
use crate::{
    ColorScheme, CursorShape, DecorationMode, PlatformBackend, PlatformEvent, RawSurfaceHandle,
    SystemPreferences, WindowConfig, WindowId, WindowKind,
};

impl Win32Platform {
    /// Maximizes or restores `window`.
    pub fn set_maximized(&mut self, window: WindowId, maximized: bool) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            let cmd = if maximized { SW_MAXIMIZE } else { SW_RESTORE };
            // SAFETY: `hwnd` is a valid window owned by this thread.
            unsafe {
                let _ = ShowWindow(hwnd, cmd);
            }
        }
    }

    /// Minimizes `window` to the Windows taskbar.
    pub fn set_minimized(&mut self, window: WindowId) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            // SAFETY: `hwnd` is a valid window owned by this thread.
            unsafe {
                let _ = ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
    }

    /// Initiates native interactive edge resize for CSD borders (`edges` uses `xdg_toplevel` bitmask).
    pub fn start_window_resize(&mut self, window: WindowId, edges: u32) {
        let Some(wmsz) = edges_to_wmsz(edges) else {
            return;
        };
        let hwnd = self.release_capture_state(window);
        if !hwnd.is_null() {
            // SAFETY: `ReleaseCapture` + `WM_SYSCOMMAND(SC_SIZE | wmsz)` is standard Win32 CSD resize.
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_SYSCOMMAND, SC_SIZE | wmsz, 0);
            }
        }
    }

    /// Updates native IMM32 IME composition/candidate anchor box for `window`.
    pub fn set_ime_state(&mut self, window: WindowId, active: bool, cursor_rect: Option<Rect>) {
        let target = self
            .shared
            .borrow()
            .windows
            .get(&window)
            .map(|w| (w.hwnd, w.scale_factor));
        if let Some((hwnd, scale)) = target {
            set_ime_anchor(hwnd, active, cursor_rect, scale);
        }
    }

    /// Destroys the native Win32 window and removes it from tracking.
    pub fn destroy_window(&mut self, window: WindowId) {
        let removed = self.shared.borrow_mut().windows.remove(&window);
        if let Some(entry) = removed {
            if let Some(owner_id) = entry.modal_owner {
                let owner_hwnd = self.window_hwnd(owner_id);
                if !owner_hwnd.is_null() {
                    // SAFETY: re-enabling and focusing owner window when its modal dialog closes.
                    unsafe {
                        let _ = EnableWindow(owner_hwnd, 1);
                        let _ = SetForegroundWindow(owner_hwnd);
                    }
                }
            }
            if !entry.hwnd.is_null() {
                // SAFETY: `hwnd` belongs to this thread; `WM_NCDESTROY` cleans up `WindowUserData`.
                unsafe {
                    let _ = DestroyWindow(entry.hwnd);
                }
            }
        }
    }

    /// Presents an RGBA8 software frame directly onto `window` via GDI `SetDIBitsToDevice`
    /// (zero-dependency CPU fallback when Vulkan is unavailable).
    pub fn present_rgba8_gdi(
        &mut self,
        window: WindowId,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> io::Result<()> {
        if width == 0
            || height == 0
            || i32::try_from(width).is_err()
            || i32::try_from(height).is_err()
        {
            return Ok(());
        }
        let Some(expected) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return Ok(());
        };
        if rgba.len() < expected {
            return Ok(());
        }
        let hwnd = self.window_hwnd(window);
        if hwnd.is_null() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown WindowId"));
        }

        // Convert RGBA8 -> BGRA8 into a reusable scratch buffer (top-down DIB via negative `biHeight`).
        self.gdi_bgra_scratch.resize(expected, 0);
        for (src, dst) in rgba[..expected]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(self.gdi_bgra_scratch.as_chunks_mut::<4>().0.iter_mut())
        {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
        }

        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as DWORD,
                biWidth: width as i32,
                biHeight: -(height as i32), // Top-down scanline order
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };

        // SAFETY: `hdc` obtained via `GetDC` is always released via `ReleaseDC`; `gdi_bgra_scratch`
        // holds exactly `width * height * 4` bytes matching `bmi`.
        unsafe {
            let hdc = GetDC(hwnd);
            if hdc.is_null() {
                return Err(last_os_error("GetDC"));
            }
            let _ = SetDIBitsToDevice(
                hdc,
                0,
                0,
                width,
                height,
                0,
                0,
                0,
                height,
                self.gdi_bgra_scratch.as_ptr().cast::<c_void>(),
                &raw const bmi,
                DIB_RGB_COLORS,
            );
            let _ = ReleaseDC(hwnd, hdc);
        }
        Ok(())
    }

    /// Presents a premultiplied/straight BGRA8 frame directly onto `window` via GDI without
    /// channel-swapping overhead.
    pub fn present_bgra8_gdi(
        &self,
        window: WindowId,
        width: u32,
        height: u32,
        bgra: &[u8],
    ) -> io::Result<()> {
        if width == 0
            || height == 0
            || i32::try_from(width).is_err()
            || i32::try_from(height).is_err()
        {
            return Ok(());
        }
        let Some(expected) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return Ok(());
        };
        if bgra.len() < expected {
            return Ok(());
        }
        let hwnd = self.window_hwnd(window);
        if hwnd.is_null() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "unknown WindowId"));
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as DWORD,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        // SAFETY: `hdc` is always released; `bgra` has at least `width * height * 4` bytes.
        unsafe {
            let hdc = GetDC(hwnd);
            if hdc.is_null() {
                return Err(last_os_error("GetDC"));
            }
            let _ = SetDIBitsToDevice(
                hdc,
                0,
                0,
                width,
                height,
                0,
                0,
                0,
                height,
                bgra.as_ptr().cast::<c_void>(),
                &raw const bmi,
                DIB_RGB_COLORS,
            );
            let _ = ReleaseDC(hwnd, hdc);
        }
        Ok(())
    }

    /// Clears tracked mouse-capture balance before handing pointer capture off to a Win32 modal
    /// drag/resize loop (which consumes the releasing button-up message internally).
    fn release_capture_state(&self, window: WindowId) -> HWND {
        let mut st = self.shared.borrow_mut();
        if let Some(entry) = st.windows.get_mut(&window) {
            entry.mouse_capture_count = 0;
            entry.hwnd
        } else {
            ptr::null_mut()
        }
    }
}

impl PlatformBackend for Win32Platform {
    fn create_window(&mut self, config: WindowConfig) -> io::Result<WindowId> {
        let raw_id = self.next_window_id;
        self.next_window_id = self.next_window_id.wrapping_add(1).max(1);
        let window_id = WindowId(NonZeroU32::new(raw_id).expect("non-zero window id"));

        let csd = config.prefer_client_decorations;
        let owner_hwnd = config
            .parent
            .map_or(ptr::null_mut(), |p| self.window_hwnd(p));
        let modal_owner = if config.kind == WindowKind::Modal && !owner_hwnd.is_null() {
            config.parent
        } else {
            None
        };
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_CLIPSIBLINGS;
        let ex_style = match config.kind {
            WindowKind::Normal => WS_EX_APPWINDOW | WS_EX_ACCEPTFILES,
            WindowKind::Utility | WindowKind::Modal => WS_EX_TOOLWINDOW | WS_EX_ACCEPTFILES,
        };
        let title_w = to_wide_null(&config.title);

        let mut frame_rect = RECT {
            left: 0,
            top: 0,
            right: config.size.width.round().max(1.0) as i32,
            bottom: config.size.height.round().max(1.0) as i32,
        };
        if !csd {
            // SAFETY: Adjusts desired client size to include standard Win32 titlebar/borders.
            unsafe {
                adjust_window_rect_for_dpi(
                    &mut frame_rect,
                    style,
                    ex_style,
                    USER_DEFAULT_SCREEN_DPI,
                );
            }
        }
        let init_w = (frame_rect.right - frame_rect.left).max(1);
        let init_h = (frame_rect.bottom - frame_rect.top).max(1);

        // Pre-insert window entry with placeholder HWND so `WM_NCCALCSIZE` / `WM_GETMINMAXINFO`
        // during `CreateWindowExW` immediately see `csd` and `min_size`!
        {
            let mut st = self.shared.borrow_mut();
            st.windows.insert(
                window_id,
                WindowEntry {
                    hwnd: ptr::null_mut(),
                    modal_owner,
                    logical_size: config.size,
                    min_size: iney_math::OptSize::from_option(config.min_size),
                    scale_factor: 1.0,
                    client_side_decorations: csd,
                    cursor_shape: CursorShape::Default,
                    mouse_tracked: false,
                    mouse_capture_count: 0,
                    configured: false,
                    surrogates: Utf16SurrogateDecoder::default(),
                },
            );
        }

        let attached = Rc::new(Cell::new(false));
        let user_data = Box::new(WindowUserData {
            window_id,
            shared: Rc::clone(&self.shared),
            attached: Rc::clone(&attached),
        });
        let user_data_ptr = Box::into_raw(user_data);

        // SAFETY: All pointers are valid; `user_data_ptr` ownership transfers to `GWLP_USERDATA`
        // inside `WM_NCCREATE` and is reclaimed in `WM_NCDESTROY` (or below if creation fails early).
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                self.class_name_w.as_ptr(),
                title_w.as_ptr(),
                style,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                init_w,
                init_h,
                owner_hwnd,
                ptr::null_mut(),
                self.hinstance,
                user_data_ptr.cast::<c_void>(),
            )
        };

        if hwnd.is_null() {
            self.shared.borrow_mut().windows.remove(&window_id);
            if !attached.get() {
                // SAFETY: `WM_NCCREATE` never ran, so `user_data_ptr` was never attached/freed.
                unsafe {
                    drop(Box::from_raw(user_data_ptr));
                }
            }
            return Err(last_os_error("CreateWindowExW"));
        }

        // Query actual per-monitor DPI and adjust initial physical window size if > 96 DPI.
        // SAFETY: `hwnd` is a newly created valid window handle.
        let dpi = unsafe { get_dpi_for_window(hwnd) };
        let scale = dpi_to_scale(dpi);
        let dark_mode = self.shared.borrow().preferences.color_scheme == ColorScheme::Dark;

        // SAFETY: Valid `hwnd`; applies DWM dark mode, Win11 rounded corners, and CSD shadow frame.
        unsafe {
            DragAcceptFiles(hwnd, 1);
            apply_dwm_chrome(hwnd, dark_mode, csd);
        }

        if (scale - 1.0).abs() > 0.01 {
            let mut scaled = RECT {
                left: 0,
                top: 0,
                right: (config.size.width * scale).round().max(1.0) as i32,
                bottom: (config.size.height * scale).round().max(1.0) as i32,
            };
            if !csd {
                // SAFETY: Computes DPI-scaled outer frame dimensions.
                unsafe {
                    adjust_window_rect_for_dpi(&mut scaled, style, ex_style, dpi);
                }
            }
            let sw = (scaled.right - scaled.left).max(1);
            let sh = (scaled.bottom - scaled.top).max(1);
            // SAFETY: Resizes window to match logical `config.size` at actual monitor DPI.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    0,
                    0,
                    sw,
                    sh,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        } else if csd {
            // Trigger `WM_NCCALCSIZE` once after DWM frame extension so non-client area recalculates cleanly.
            // SAFETY: Valid `hwnd`.
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    ptr::null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
                );
            }
        }

        // Read actual resulting client size after DPI & frame adjustment.
        let mut client_rect = RECT::default();
        // SAFETY: Valid `hwnd`.
        unsafe {
            let _ = GetClientRect(hwnd, &raw mut client_rect);
        }
        let logical_w = ((client_rect.right - client_rect.left).max(1) as f32) / scale;
        let logical_h = ((client_rect.bottom - client_rect.top).max(1) as f32) / scale;
        let logical_size = Size::new(logical_w, logical_h);

        {
            let mut st = self.shared.borrow_mut();
            if let Some(win) = st.windows.get_mut(&window_id) {
                win.hwnd = hwnd;
                win.scale_factor = scale;
                win.logical_size = logical_size;
                win.configured = true;
            }
            let mode = if csd {
                DecorationMode::ClientSide
            } else {
                DecorationMode::ServerSide
            };
            st.events.push(PlatformEvent::DecorationModeChanged {
                window: window_id,
                mode,
            });
            st.events.push(PlatformEvent::Resized {
                window: window_id,
                logical_size,
                scale_factor: scale,
            });
            let present_time_ns = st.start_instant.elapsed().as_nanos() as u64;
            st.events.push(PlatformEvent::RedrawRequested {
                window: window_id,
                present_time_ns,
            });
        }

        // SAFETY: Reveal the configured window cleanly (and disable owner when modal).
        unsafe {
            if modal_owner.is_some() && !owner_hwnd.is_null() {
                let _ = EnableWindow(owner_hwnd, 0);
            }
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = UpdateWindow(hwnd);
        }

        Ok(window_id)
    }

    fn set_title(&mut self, window: WindowId, title: &str) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            let wide = to_wide_null(title);
            // SAFETY: `wide` is NUL-terminated UTF-16 and `hwnd` is valid.
            unsafe {
                let _ = SetWindowTextW(hwnd, wide.as_ptr());
            }
        }
    }

    fn set_cursor(&mut self, window: WindowId, shape: CursorShape) {
        let cursor = {
            let mut st = self.shared.borrow_mut();
            let changed = st.windows.get_mut(&window).is_some_and(|w| {
                if w.cursor_shape == shape {
                    false
                } else {
                    w.cursor_shape = shape;
                    true
                }
            });
            if !changed {
                return;
            }
            st.cursor_handle(shape)
        };
        if !cursor.is_null() {
            // SAFETY: Valid system `HCURSOR`.
            unsafe {
                let _ = SetCursor(cursor);
            }
        }
    }

    fn request_redraw(&mut self, window: WindowId) {
        let hwnd = self.window_hwnd(window);
        if !hwnd.is_null() {
            // SAFETY: Marks entire client area dirty without erasing background.
            unsafe {
                let _ = InvalidateRect(hwnd, ptr::null(), 0);
            }
        }
    }

    fn start_window_drag(&mut self, window: WindowId) {
        let hwnd = self.release_capture_state(window);
        if !hwnd.is_null() {
            // SAFETY: Standard Win32 interactive CSD titlebar drag sequence.
            unsafe {
                let _ = ReleaseCapture();
                let _ = SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as WPARAM, 0);
            }
        }
    }

    fn set_clipboard_text(&mut self, text: String) {
        set_clipboard_text(self.any_hwnd(), &text);
    }

    fn clipboard_text(&mut self) -> Option<String> {
        get_clipboard_text(self.any_hwnd())
    }

    fn preferences(&self) -> SystemPreferences {
        self.shared.borrow().preferences
    }

    fn surface_handle(&self, window: WindowId) -> Option<RawSurfaceHandle> {
        let hwnd = self.window_hwnd(window);
        if hwnd.is_null() {
            None
        } else {
            Some(RawSurfaceHandle::Win32 {
                hwnd: hwnd as isize,
                hinstance: self.hinstance as isize,
            })
        }
    }
}
