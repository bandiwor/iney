//! Win32 pointer, wheel, keyboard, UTF-16 text, IMM32 IME, and `WM_DROPFILES` handlers
//! dispatched from [`super::wndproc`].

use std::cell::RefCell;
use std::path::PathBuf;
use std::ptr;
use std::rc::Rc;

use iney_math::Point;

use super::backend::SharedState;
use crate::windows::ime::read_composition;
use crate::windows::keys::{
    VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT, VK_SPACE, horizontal_wheel_to_scroll,
    vertical_wheel_to_scroll, vk_to_key,
};
use crate::windows::sys::{
    DWORD, DragFinish, DragQueryFileW, DragQueryPoint, GetKeyState, HDROP, HWND, LPARAM, POINT,
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, UINT, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_XBUTTONDOWN,
    WM_XBUTTONUP, WPARAM, XBUTTON1, get_x_lparam, get_y_lparam, hiword,
};
use crate::{ImeEvent, Key, Modifiers, MouseButton, PlatformEvent, WindowId};

pub(super) fn handle_mouse_move(
    hwnd: HWND,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    lparam: LPARAM,
) {
    let need_track = if let Ok(mut st) = shared.try_borrow_mut() {
        let (pos, track) = if let Some(win) = st.windows.get_mut(&window_id) {
            let s = win.scale_factor.max(0.5);
            let pos = Point::new(
                (get_x_lparam(lparam) as f32) / s,
                (get_y_lparam(lparam) as f32) / s,
            );
            let track = !win.mouse_tracked;
            win.mouse_tracked = true;
            (Some(pos), track)
        } else {
            (None, false)
        };
        if let Some(position) = pos {
            st.events.push(PlatformEvent::PointerMoved {
                window: window_id,
                position,
            });
        }
        track
    } else {
        false
    };
    if need_track {
        let mut tme = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as DWORD,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `tme` is fully initialized with accurate `cbSize` and valid `hwnd`.
        unsafe {
            let _ = TrackMouseEvent(&raw mut tme);
        }
    }
}

pub(super) fn handle_mouse_button(
    hwnd: HWND,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    button: MouseButton,
    pressed: bool,
    lparam: LPARAM,
) {
    let capture_action = if let Ok(mut st) = shared.try_borrow_mut() {
        let (pos, action) = if let Some(win) = st.windows.get_mut(&window_id) {
            let s = win.scale_factor.max(0.5);
            let pos = Point::new(
                (get_x_lparam(lparam) as f32) / s,
                (get_y_lparam(lparam) as f32) / s,
            );
            let act = if pressed {
                let first = win.mouse_capture_count == 0;
                win.mouse_capture_count = win.mouse_capture_count.saturating_add(1);
                first.then_some(true)
            } else {
                let had_capture = win.mouse_capture_count > 0;
                win.mouse_capture_count = win.mouse_capture_count.saturating_sub(1);
                (had_capture && win.mouse_capture_count == 0).then_some(false)
            };
            (Some(pos), act)
        } else {
            (None, None)
        };
        if let Some(position) = pos {
            st.events.push(PlatformEvent::ModifiersChanged {
                window: window_id,
                modifiers: current_modifiers(),
            });
            st.events.push(PlatformEvent::PointerButton {
                window: window_id,
                button,
                pressed,
                position,
            });
        }
        action
    } else {
        None
    };

    // SAFETY: Capture changes occur strictly outside any `RefCell` borrow.
    unsafe {
        match capture_action {
            Some(true) => {
                let _ = SetCapture(hwnd);
            }
            Some(false) => {
                let _ = ReleaseCapture();
            }
            None => {}
        }
    }
}

pub(super) fn handle_wheel(
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    wparam: WPARAM,
    horizontal: bool,
) {
    let delta = hiword(wparam) as i16;
    let (delta_x, delta_y) = if horizontal {
        (horizontal_wheel_to_scroll(delta), 0.0)
    } else {
        (0.0, vertical_wheel_to_scroll(delta))
    };
    if let Ok(mut st) = shared.try_borrow_mut() {
        st.events.push(PlatformEvent::ModifiersChanged {
            window: window_id,
            modifiers: current_modifiers(),
        });
        st.events.push(PlatformEvent::Scroll {
            window: window_id,
            delta_x,
            delta_y,
            is_discrete: true,
        });
    }
}

pub(super) fn handle_key_down(
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    wparam: WPARAM,
    lparam: LPARAM,
) {
    let vk = wparam as u32;
    let modifiers = current_modifiers();
    let repeat = ((lparam >> 30) & 1) != 0;
    if let Some(key) = vk_to_key(vk, modifiers) {
        let text = if vk == VK_SPACE && !modifiers.ctrl && !modifiers.alt && !modifiers.super_key {
            Some(String::from(" "))
        } else {
            None
        };
        if let Ok(mut st) = shared.try_borrow_mut() {
            st.events.push(PlatformEvent::KeyInput {
                window: window_id,
                key,
                pressed: true,
                repeat,
                modifiers,
                text,
            });
        }
    } else if let Ok(mut st) = shared.try_borrow_mut() {
        st.events.push(PlatformEvent::ModifiersChanged {
            window: window_id,
            modifiers,
        });
    }
}

pub(super) fn handle_key_up(
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    wparam: WPARAM,
) {
    let vk = wparam as u32;
    let modifiers = current_modifiers();
    if let Some(key) = vk_to_key(vk, modifiers) {
        if let Ok(mut st) = shared.try_borrow_mut() {
            st.events.push(PlatformEvent::KeyInput {
                window: window_id,
                key,
                pressed: false,
                repeat: false,
                modifiers,
                text: None,
            });
        }
    } else if let Ok(mut st) = shared.try_borrow_mut() {
        st.events.push(PlatformEvent::ModifiersChanged {
            window: window_id,
            modifiers,
        });
    }
}

pub(super) fn handle_char(
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    wparam: WPARAM,
    lparam: LPARAM,
) {
    let unit = (wparam & 0xFFFF) as u16;
    let modifiers = current_modifiers();
    // Skip Ctrl+letter control codes, while still allowing AltGr (`ctrl && alt`).
    if (modifiers.alt || !modifiers.ctrl) && !modifiers.super_key {
        let repeat = ((lparam >> 30) & 1) != 0;
        if let Ok(mut st) = shared.try_borrow_mut() {
            let decoded = st
                .windows
                .get_mut(&window_id)
                .and_then(|win| win.surrogates.push(unit));
            if let Some(ch) = decoded {
                let mut buf = [0_u8; 4];
                let txt = ch.encode_utf8(&mut buf).to_owned();
                st.events.push(PlatformEvent::KeyInput {
                    window: window_id,
                    key: Key::Character(ch),
                    pressed: true,
                    repeat,
                    modifiers,
                    text: Some(txt),
                });
            }
        }
    }
}

pub(super) fn handle_ime_composition(
    hwnd: HWND,
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    lparam: LPARAM,
) {
    let update = read_composition(hwnd, lparam as DWORD);
    if let Ok(mut st) = shared.try_borrow_mut() {
        if let Some(text) = update.commit {
            st.events.push(PlatformEvent::Ime {
                window: window_id,
                event: ImeEvent::Commit(text),
            });
        }
        if let Some((text, cursor)) = update.preedit {
            st.events.push(PlatformEvent::Ime {
                window: window_id,
                event: ImeEvent::Preedit { text, cursor },
            });
        }
    }
}

pub(super) fn handle_drop_files(
    window_id: WindowId,
    shared: &Rc<RefCell<SharedState>>,
    hdrop: HDROP,
) {
    if hdrop.is_null() {
        return;
    }
    let mut pt = POINT::default();
    let mut paths = Vec::new();

    // SAFETY: Standard Win32 `WM_DROPFILES` extraction; `DragFinish` always frees `hdrop`.
    unsafe {
        let _ = DragQueryPoint(hdrop, &raw mut pt);
        let count = DragQueryFileW(hdrop, u32::MAX, ptr::null_mut(), 0);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, ptr::null_mut(), 0);
            if len == 0 {
                continue;
            }
            let mut buf = vec![0_u16; (len as usize) + 1];
            let written = DragQueryFileW(hdrop, i, buf.as_mut_ptr(), buf.len() as UINT);
            if written > 0 {
                paths.push(PathBuf::from(String::from_utf16_lossy(
                    &buf[..written as usize],
                )));
            }
        }
        DragFinish(hdrop);
    }

    if paths.is_empty() {
        return;
    }

    if let Ok(mut st) = shared.try_borrow_mut() {
        let scale = st
            .windows
            .get(&window_id)
            .map_or(1.0, |w| w.scale_factor.max(0.5));
        let position = Point::new((pt.x as f32) / scale, (pt.y as f32) / scale);
        st.events.push(PlatformEvent::FilesDropped {
            window: window_id,
            position,
            paths,
        });
    }
}

pub(super) fn mouse_button_from_msg(msg: UINT, wparam: WPARAM) -> MouseButton {
    match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => MouseButton::Left,
        WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
        WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            if hiword(wparam) == XBUTTON1 {
                MouseButton::Back
            } else {
                MouseButton::Forward
            }
        }
        _ => MouseButton::Other(0),
    }
}

fn current_modifiers() -> Modifiers {
    // SAFETY: `GetKeyState` reads the synchronous key state at the time the current message was queued.
    unsafe {
        Modifiers {
            shift: (GetKeyState(VK_SHIFT as i32) & (0x8000_u16 as i16)) != 0,
            ctrl: (GetKeyState(VK_CONTROL as i32) & (0x8000_u16 as i16)) != 0,
            alt: (GetKeyState(VK_MENU as i32) & (0x8000_u16 as i16)) != 0,
            super_key: ((GetKeyState(VK_LWIN as i32) | GetKeyState(VK_RWIN as i32))
                & (0x8000_u16 as i16))
                != 0,
        }
    }
}
