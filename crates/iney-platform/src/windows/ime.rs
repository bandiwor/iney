//! Win32 IMM32 IME composition/candidate positioning and UTF-16 composition string extraction.

use std::ffi::c_void;
use std::ptr;

use iney_math::Rect;

use crate::windows::sys::{
    CANDIDATEFORM, CFS_EXCLUDE, CFS_FORCE_POSITION, COMPOSITIONFORM, DWORD, GCS_COMPSTR,
    GCS_CURSORPOS, GCS_RESULTSTR, HIMC, HWND, ImmGetCompositionStringW, ImmGetContext,
    ImmReleaseContext, ImmSetCandidateWindow, ImmSetCompositionWindow, POINT, RECT,
};

/// Positions the native Windows IME composition & candidate popups at the focused `text_input` rect.
pub fn set_ime_anchor(hwnd: HWND, active: bool, cursor_rect: Option<Rect>, scale_factor: f32) {
    if !active {
        return;
    }
    let Some(rect) = cursor_rect else {
        return;
    };
    let s = scale_factor.max(0.5);
    let left = (rect.left() * s).round() as i32;
    let top = (rect.top() * s).round() as i32;
    let right = (rect.right() * s).round() as i32;
    let bottom = (rect.bottom() * s).round() as i32;

    // SAFETY: `himc` obtained from `ImmGetContext(hwnd)` is always released via `ImmReleaseContext`.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return;
        }
        let comp = COMPOSITIONFORM {
            dwStyle: CFS_FORCE_POSITION,
            ptCurrentPos: POINT { x: left, y: bottom },
            rcArea: RECT {
                left,
                top,
                right,
                bottom,
            },
        };
        let _ = ImmSetCompositionWindow(himc, &raw const comp);

        let cand = CANDIDATEFORM {
            dwIndex: 0,
            dwStyle: CFS_EXCLUDE,
            ptCurrentPos: POINT { x: left, y: bottom },
            rcArea: RECT {
                left,
                top,
                right,
                bottom,
            },
        };
        let _ = ImmSetCandidateWindow(himc, &raw const cand);
        let _ = ImmReleaseContext(hwnd, himc);
    }
}

/// Preedit and commit strings extracted from a `WM_IME_COMPOSITION` message.
pub struct CompositionUpdate {
    pub preedit: Option<(String, Option<(usize, usize)>)>,
    pub commit: Option<String>,
}

/// Extracts preedit text + cursor offset (`GCS_COMPSTR`) and committed text (`GCS_RESULTSTR`)
/// during `WM_IME_COMPOSITION`.
pub fn read_composition(hwnd: HWND, flags: DWORD) -> CompositionUpdate {
    // SAFETY: `himc` is checked for null and released before returning.
    unsafe {
        let himc = ImmGetContext(hwnd);
        if himc.is_null() {
            return CompositionUpdate {
                preedit: None,
                commit: None,
            };
        }

        let commit = if (flags & GCS_RESULTSTR) != 0 {
            read_imm_string(himc, GCS_RESULTSTR)
        } else {
            None
        };

        let preedit = if (flags & GCS_COMPSTR) != 0 {
            read_imm_string(himc, GCS_COMPSTR).map(|text| {
                let cursor_units =
                    ImmGetCompositionStringW(himc, GCS_CURSORPOS, ptr::null_mut(), 0);
                let cursor = if cursor_units >= 0 {
                    let byte_idx = utf16_offset_to_utf8_byte(&text, cursor_units as usize);
                    Some((byte_idx, byte_idx))
                } else {
                    None
                };
                (text, cursor)
            })
        } else {
            None
        };

        let _ = ImmReleaseContext(hwnd, himc);
        CompositionUpdate { preedit, commit }
    }
}

unsafe fn read_imm_string(himc: HIMC, index: DWORD) -> Option<String> {
    let byte_len = unsafe { ImmGetCompositionStringW(himc, index, ptr::null_mut(), 0) };
    if byte_len < 0 {
        return None;
    }
    if byte_len == 0 {
        return Some(String::new());
    }
    let u16_len = (byte_len as usize).div_ceil(2);
    let mut buf = vec![0_u16; u16_len];
    let written = unsafe {
        ImmGetCompositionStringW(
            himc,
            index,
            buf.as_mut_ptr().cast::<c_void>(),
            (u16_len * 2) as DWORD,
        )
    };
    if written < 0 {
        return None;
    }
    let valid_u16 = (written as usize) / 2;
    Some(String::from_utf16_lossy(&buf[..valid_u16.min(buf.len())]))
}

fn utf16_offset_to_utf8_byte(s: &str, utf16_pos: usize) -> usize {
    let mut units = 0_usize;
    for (byte_idx, ch) in s.char_indices() {
        if units >= utf16_pos {
            return byte_idx;
        }
        units += ch.len_utf16();
    }
    s.len()
}
