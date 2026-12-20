//! Native Win32 Unicode (`CF_UNICODETEXT`) clipboard access via raw `extern "system"` FFI.

use std::ptr;

use crate::windows::keys::{
    from_wide_null, normalize_clipboard_in, normalize_clipboard_out, to_wide_null,
};
use crate::windows::sys::{
    CF_UNICODETEXT, CloseClipboard, EmptyClipboard, GMEM_MOVEABLE, GetClipboardData, GlobalAlloc,
    GlobalFree, GlobalLock, GlobalSize, GlobalUnlock, HWND, OpenClipboard, SetClipboardData,
};

struct ClipboardGuard;

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: Only constructed immediately after a successful `OpenClipboard`.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

/// Reads UTF-8 text from the Windows clipboard (`CF_UNICODETEXT`), normalizing `\r\n` -> `\n`.
pub fn get_clipboard_text(owner: HWND) -> Option<String> {
    // SAFETY: Win32 clipboard sequence guarded by RAII `ClipboardGuard`.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return None;
        }
        let _guard = ClipboardGuard;
        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            return None;
        }
        let byte_len = GlobalSize(handle);
        if byte_len < 2 {
            return None;
        }
        let ptr = GlobalLock(handle).cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        let slice = std::slice::from_raw_parts(ptr, byte_len / 2);
        let decoded = from_wide_null(slice);
        let _ = GlobalUnlock(handle);
        Some(normalize_clipboard_in(&decoded))
    }
}

/// Writes UTF-8 text to the Windows clipboard as `CF_UNICODETEXT` (with `\r\n` line endings).
pub fn set_clipboard_text(owner: HWND, text: &str) {
    let normalized = normalize_clipboard_out(text);
    let wide = to_wide_null(&normalized);
    let byte_len = wide.len() * size_of::<u16>();

    // SAFETY: Win32 clipboard sequence; `hmem` ownership passes to OS on `SetClipboardData` success
    // and is freed via `GlobalFree` on any failure path.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return;
        }
        let _guard = ClipboardGuard;
        if EmptyClipboard() == 0 {
            return;
        }
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            return;
        }
        let dst = GlobalLock(hmem).cast::<u16>();
        if dst.is_null() {
            let _ = GlobalFree(hmem);
            return;
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        let _ = GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            let _ = GlobalFree(hmem);
        }
    }
}
