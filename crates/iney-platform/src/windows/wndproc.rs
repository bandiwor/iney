//! Win32 window procedure (`wndproc`) message dispatcher and window chrome/resize/DPI/lifecycle
//! message handlers.

use std::cell::RefCell;
use std::ptr;
use std::rc::Rc;

use iney_math::Size;

use super::backend::{SharedState, WindowUserData};
use super::input::{
    handle_char, handle_drop_files, handle_ime_composition, handle_key_down, handle_key_up,
    handle_mouse_button, handle_mouse_move, handle_wheel, mouse_button_from_msg,
};
use crate::windows::keys::dpi_to_scale;
use crate::windows::prefs::{apply_dwm_chrome, query_system_preferences};
use crate::windows::sys::{
    BeginPaint, CREATESTRUCTW, DefWindowProcW, EnableWindow, EndPaint, GWLP_USERDATA,
    GetClientRect, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, HDROP, HTBOTTOM,
    HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, HWND,
    IsZoomed, LPARAM, LRESULT, MINMAXINFO, NCCALCSIZE_PARAMS, PAINTSTRUCT, RECT, SIZE_MINIMIZED,
    SM_CXPADDEDBORDER, SM_CXSIZEFRAME, SM_CYSIZEFRAME, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor,
    SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, UINT, WM_CHAR, WM_CLOSE, WM_DESTROY,
    WM_DPICHANGED, WM_DROPFILES, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_IME_COMPOSITION,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSELEAVE,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETCURSOR, WM_SETFOCUS, WM_SETTINGCHANGE, WM_SIZE,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_THEMECHANGED, WM_XBUTTONDOWN, WM_XBUTTONUP, WPARAM,
    get_x_lparam, get_y_lparam, hiword, loword,
};
use crate::{ColorScheme, ImeEvent, PlatformEvent, WindowId};

const CSD_RESIZE_BORDER_LOGICAL: f32 = 6.0;
const WM_CAPTURECHANGED: UINT = 0x0215;

pub(super) unsafe extern "system" fn wndproc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = lparam as *const CREATESTRUCTW;
        if !cs.is_null() {
            // SAFETY: Win32 guarantees `lparam` points to a valid `CREATESTRUCTW` during `WM_NCCREATE`.
            let user_ptr = unsafe { (*cs).lpCreateParams }.cast::<WindowUserData>();
            if !user_ptr.is_null() {
                // SAFETY: `user_ptr` came from `Box::into_raw` in `create_window` and is exclusively
                // owned by this window until `WM_NCDESTROY`.
                unsafe {
                    (*user_ptr).attached.set(true);
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, user_ptr as isize);
                }
            }
        }
        // SAFETY: Standard Win32 default handling for `WM_NCCREATE`.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: Reading `GWLP_USERDATA` for a valid `HWND` has no preconditions.
    let raw_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowUserData;
    if raw_ptr.is_null() {
        // SAFETY: Standard Win32 default handling when no user data is attached.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    if msg == WM_NCDESTROY {
        // SAFETY: `raw_ptr` was allocated via `Box::into_raw` in `create_window` and attached
        // during `WM_NCCREATE`; zeroing `GWLP_USERDATA` ensures it is reclaimed exactly once.
        let boxed = unsafe {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            Box::from_raw(raw_ptr)
        };
        let owner_to_reenable = if let Ok(mut st) = boxed.shared.try_borrow_mut() {
            st.windows
                .remove(&boxed.window_id)
                .and_then(|entry| entry.modal_owner)
                .and_then(|owner_id| st.windows.get(&owner_id).map(|w| w.hwnd))
                .filter(|h| !h.is_null())
        } else {
            None
        };
        drop(boxed);
        if let Some(owner_hwnd) = owner_to_reenable {
            // SAFETY: Re-enabling owner window outside `RefCell` borrow if a modal window was
            // destroyed without going through `Win32Platform::destroy_window`.
            unsafe {
                let _ = EnableWindow(owner_hwnd, 1);
                let _ = SetForegroundWindow(owner_hwnd);
            }
        }
        // SAFETY: Standard Win32 default handling for `WM_NCDESTROY`.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }

    // SAFETY: `raw_ptr` remains valid until `WM_NCDESTROY` above.
    let (window_id, shared) = unsafe { ((*raw_ptr).window_id, Rc::clone(&(*raw_ptr).shared)) };

    match msg {
        WM_ERASEBKGND => 1,

        WM_NCCALCSIZE if wparam != 0 => {
            handle_nc_calc_size(hwnd, msg, wparam, lparam, window_id, &shared)
        }

        WM_NCHITTEST => handle_nc_hit_test(hwnd, msg, wparam, lparam, window_id, &shared),

        WM_GETMINMAXINFO => {
            let mmi = lparam as *mut MINMAXINFO;
            if !mmi.is_null()
                && let Ok(st) = shared.try_borrow()
                && let Some(win) = st.windows.get(&window_id)
                && let Some(min_sz) = win.min_size.get()
            {
                let s = win.scale_factor.max(0.5);
                // SAFETY: Win32 guarantees `lparam` points to a mutable `MINMAXINFO` struct.
                unsafe {
                    (*mmi).ptMinTrackSize.x = (min_sz.width * s).round().max(1.0) as i32;
                    (*mmi).ptMinTrackSize.y = (min_sz.height * s).round().max(1.0) as i32;
                }
                return 0;
            }
            // SAFETY: Standard Win32 default handling for `WM_GETMINMAXINFO`.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_DPICHANGED => {
            handle_dpi_changed(hwnd, wparam, lparam, window_id, &shared);
            0
        }

        WM_SIZE => {
            if wparam != SIZE_MINIMIZED {
                let pw = f32::from(loword(lparam as usize)).max(1.0);
                let ph = f32::from(hiword(lparam as usize)).max(1.0);
                if let Ok(mut st) = shared.try_borrow_mut()
                    && let Some(win) = st.windows.get_mut(&window_id)
                {
                    let scale = win.scale_factor.max(0.5);
                    let logical_size = Size::new(pw / scale, ph / scale);
                    win.logical_size = logical_size;
                    win.configured = true;
                    st.events.push(PlatformEvent::Resized {
                        window: window_id,
                        logical_size,
                        scale_factor: scale,
                    });
                }
            }
            0
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT {
                hdc: ptr::null_mut(),
                fErase: 0,
                rcPaint: RECT::default(),
                fRestore: 0,
                fIncUpdate: 0,
                rgbReserved: [0; 32],
            };
            // SAFETY: Paired `BeginPaint` / `EndPaint` validates the update region on `hwnd`.
            unsafe {
                let _ = BeginPaint(hwnd, &raw mut ps);
                let _ = EndPaint(hwnd, &raw const ps);
            }
            if let Ok(mut st) = shared.try_borrow_mut() {
                let ts = st.start_instant.elapsed().as_nanos() as u64;
                st.events.push(PlatformEvent::RedrawRequested {
                    window: window_id,
                    present_time_ns: ts,
                });
            }
            0
        }

        WM_CLOSE => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events
                    .push(PlatformEvent::CloseRequested { window: window_id });
            }
            0
        }

        WM_DESTROY => 0,

        WM_SETFOCUS => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::FocusChanged {
                    window: window_id,
                    focused: true,
                });
            }
            0
        }

        WM_KILLFOCUS => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                if let Some(win) = st.windows.get_mut(&window_id) {
                    win.surrogates.reset();
                    win.mouse_capture_count = 0;
                }
                st.events.push(PlatformEvent::FocusChanged {
                    window: window_id,
                    focused: false,
                });
            }
            0
        }

        WM_CAPTURECHANGED => {
            if !ptr::eq((lparam as HWND).cast_const(), hwnd.cast_const())
                && let Ok(mut st) = shared.try_borrow_mut()
                && let Some(win) = st.windows.get_mut(&window_id)
            {
                win.mouse_capture_count = 0;
            }
            0
        }

        WM_SETCURSOR => {
            if isize::from(loword(lparam as usize) as i16) == HTCLIENT {
                let hcur = shared.try_borrow_mut().ok().and_then(|mut st| {
                    let shape = st.windows.get(&window_id)?.cursor_shape;
                    Some(st.cursor_handle(shape))
                });
                if let Some(hcur) = hcur
                    && !hcur.is_null()
                {
                    // SAFETY: `hcur` is a valid system cursor loaded via `LoadCursorW`.
                    unsafe {
                        let _ = SetCursor(hcur);
                    }
                    return 1;
                }
            }
            // SAFETY: Standard Win32 default handling for non-client cursor areas.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_MOUSEMOVE => {
            handle_mouse_move(hwnd, window_id, &shared, lparam);
            0
        }

        WM_MOUSELEAVE => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                if let Some(win) = st.windows.get_mut(&window_id) {
                    win.mouse_tracked = false;
                }
                st.events
                    .push(PlatformEvent::PointerLeft { window: window_id });
            }
            0
        }

        WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN => {
            let button = mouse_button_from_msg(msg, wparam);
            handle_mouse_button(hwnd, window_id, &shared, button, true, lparam);
            // MSDN requires `WM_XBUTTONDOWN` to return `TRUE` (1) when handled.
            LRESULT::from(msg == WM_XBUTTONDOWN)
        }

        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP => {
            let button = mouse_button_from_msg(msg, wparam);
            handle_mouse_button(hwnd, window_id, &shared, button, false, lparam);
            // MSDN requires `WM_XBUTTONUP` to return `TRUE` (1) when handled.
            LRESULT::from(msg == WM_XBUTTONUP)
        }

        WM_MOUSEWHEEL => {
            handle_wheel(window_id, &shared, wparam, false);
            0
        }

        WM_MOUSEHWHEEL => {
            handle_wheel(window_id, &shared, wparam, true);
            0
        }

        WM_KEYDOWN | WM_SYSKEYDOWN => {
            handle_key_down(window_id, &shared, wparam, lparam);
            if msg == WM_SYSKEYDOWN {
                // SAFETY: Forward system keys (e.g. `Alt+F4`) to `DefWindowProcW`.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                0
            }
        }

        WM_KEYUP | WM_SYSKEYUP => {
            handle_key_up(window_id, &shared, wparam);
            if msg == WM_SYSKEYUP {
                // SAFETY: Forward system key releases to `DefWindowProcW`.
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                0
            }
        }

        WM_CHAR => {
            handle_char(window_id, &shared, wparam, lparam);
            0
        }

        WM_IME_STARTCOMPOSITION => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::Ime {
                    window: window_id,
                    event: ImeEvent::Enabled,
                });
            }
            // SAFETY: Standard Win32 IME default processing.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_IME_COMPOSITION => {
            handle_ime_composition(hwnd, window_id, &shared, lparam);
            // SAFETY: Standard Win32 IME default processing.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_IME_ENDCOMPOSITION => {
            if let Ok(mut st) = shared.try_borrow_mut() {
                st.events.push(PlatformEvent::Ime {
                    window: window_id,
                    event: ImeEvent::Disabled,
                });
            }
            // SAFETY: Standard Win32 IME default processing.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_DROPFILES => {
            let hdrop = wparam as HDROP;
            handle_drop_files(window_id, &shared, hdrop);
            0
        }

        WM_SETTINGCHANGE | WM_THEMECHANGED => {
            handle_setting_change(&shared);
            // SAFETY: Standard Win32 default handling for theme/setting broadcasts.
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        // SAFETY: Forward all unhandled messages to `DefWindowProcW`.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn handle_nc_calc_size(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
) -> LRESULT {
    let csd = shared
        .try_borrow()
        .ok()
        .and_then(|st| {
            st.windows
                .get(&window_id)
                .map(|w| w.client_side_decorations)
        })
        .unwrap_or(false);
    if !csd {
        // SAFETY: Standard Win32 non-client calculation for server-side decorated windows.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `IsZoomed` and `GetSystemMetrics` are safe for a valid `HWND`; `lparam` points to
    // `NCCALCSIZE_PARAMS` whenever `wparam != 0`.
    if unsafe { IsZoomed(hwnd) } != 0 {
        let params = lparam as *mut NCCALCSIZE_PARAMS;
        if !params.is_null() {
            let pad = unsafe { GetSystemMetrics(SM_CXPADDEDBORDER) };
            let fx = unsafe { GetSystemMetrics(SM_CXSIZEFRAME) } + pad;
            let fy = unsafe { GetSystemMetrics(SM_CYSIZEFRAME) } + pad;
            unsafe {
                (*params).rgrc[0].left += fx;
                (*params).rgrc[0].right -= fx;
                (*params).rgrc[0].top += fy;
                (*params).rgrc[0].bottom -= fy;
            }
        }
    }
    0
}

fn handle_nc_hit_test(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
) -> LRESULT {
    let (csd, scale) = shared
        .try_borrow()
        .ok()
        .and_then(|st| {
            st.windows
                .get(&window_id)
                .map(|w| (w.client_side_decorations, w.scale_factor))
        })
        .unwrap_or((false, 1.0));
    if !csd {
        // SAFETY: Standard Win32 hit-testing for server-side decorated windows.
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    // SAFETY: `IsZoomed` has no preconditions for a valid `HWND`.
    if unsafe { IsZoomed(hwnd) } != 0 {
        return HTCLIENT;
    }
    let mut wr = RECT::default();
    // SAFETY: `wr` is a valid stack-allocated `RECT`.
    if unsafe { GetWindowRect(hwnd, &raw mut wr) } == 0 {
        return HTCLIENT;
    }
    let x = get_x_lparam(lparam);
    let y = get_y_lparam(lparam);
    let border = (CSD_RESIZE_BORDER_LOGICAL * scale).round().max(4.0) as i32;
    let on_left = x < wr.left + border;
    let on_right = x >= wr.right - border;
    let on_top = y < wr.top + border;
    let on_bottom = y >= wr.bottom - border;
    match (on_left, on_right, on_top, on_bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, _, _, _) => HTLEFT,
        (_, true, _, _) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (_, _, _, true) => HTBOTTOM,
        _ => HTCLIENT,
    }
}

fn handle_dpi_changed(
    hwnd: HWND,
    wparam: WPARAM,
    lparam: LPARAM,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
) {
    let new_dpi = u32::from(hiword(wparam));
    let new_scale = dpi_to_scale(new_dpi);
    if let Ok(mut st) = shared.try_borrow_mut()
        && let Some(win) = st.windows.get_mut(&window_id)
    {
        win.scale_factor = new_scale;
    }
    let suggested = lparam as *const RECT;
    if !suggested.is_null() {
        // SAFETY: Win32 guarantees `lparam` points to the suggested new `RECT` during `WM_DPICHANGED`.
        let r = unsafe { *suggested };
        // SAFETY: Resizing `hwnd` to the OS-suggested per-monitor DPI rectangle.
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                ptr::null_mut(),
                r.left,
                r.top,
                (r.right - r.left).max(1),
                (r.bottom - r.top).max(1),
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }
    emit_current_size(hwnd, window_id, shared);
}

fn handle_setting_change(shared: &Rc<RefCell<SharedState>>) {
    let prefs = query_system_preferences();
    // Update DWM chrome across all live windows so secondary windows do not stay stuck in the
    // previous theme once `st.preferences` has been updated on the first broadcast message.
    let targets: Vec<(HWND, bool)> = if let Ok(mut st) = shared.try_borrow_mut() {
        if st.preferences == prefs {
            Vec::new()
        } else {
            st.preferences = prefs;
            st.events.push(PlatformEvent::PreferencesChanged(prefs));
            st.windows
                .values()
                .filter(|w| !w.hwnd.is_null())
                .map(|w| (w.hwnd, w.client_side_decorations))
                .collect()
        }
    } else {
        Vec::new()
    };
    let dark = prefs.color_scheme == ColorScheme::Dark;
    for (target_hwnd, csd) in targets {
        // SAFETY: `target_hwnd` is a live non-null window handle owned by this thread.
        unsafe {
            apply_dwm_chrome(target_hwnd, dark, csd);
        }
    }
}

fn emit_current_size(hwnd: HWND, window_id: WindowId, shared: &Rc<RefCell<SharedState>>) {
    let mut rc = RECT::default();
    // SAFETY: Valid `hwnd`.
    if unsafe { GetClientRect(hwnd, &raw mut rc) } == 0 {
        return;
    }
    if let Ok(mut st) = shared.try_borrow_mut()
        && let Some(win) = st.windows.get_mut(&window_id)
    {
        let s = win.scale_factor.max(0.5);
        let logical_size = Size::new(
            ((rc.right - rc.left).max(1) as f32) / s,
            ((rc.bottom - rc.top).max(1) as f32) / s,
        );
        win.logical_size = logical_size;
        st.events.push(PlatformEvent::Resized {
            window: window_id,
            logical_size,
            scale_factor: s,
        });
    }
}
