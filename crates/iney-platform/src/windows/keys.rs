//! Cross-platform Win32 key translation, UTF-16 surrogate decoding, DPI scaling,
//! wheel conversion, and CSD resize edge mapping.
//!
//! Kept OS-independent so it compiles and is unit-tested on every target (including Linux CI).

use std::num::NonZeroU16;

use crate::{Key, Modifiers};

// Virtual-Key codes (WinUser.h)
pub const VK_BACK: u32 = 0x08;
pub const VK_TAB: u32 = 0x09;
pub const VK_RETURN: u32 = 0x0D;
pub const VK_SHIFT: u32 = 0x10;
pub const VK_CONTROL: u32 = 0x11;
pub const VK_MENU: u32 = 0x12; // Alt
pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_SPACE: u32 = 0x20;
pub const VK_PRIOR: u32 = 0x21; // PageUp
pub const VK_NEXT: u32 = 0x22; // PageDown
pub const VK_END: u32 = 0x23;
pub const VK_HOME: u32 = 0x24;
pub const VK_LEFT: u32 = 0x25;
pub const VK_UP: u32 = 0x26;
pub const VK_RIGHT: u32 = 0x27;
pub const VK_DOWN: u32 = 0x28;
pub const VK_DELETE: u32 = 0x2E;
pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;
pub const VK_NUMPAD0: u32 = 0x60;
pub const VK_ADD: u32 = 0x6B;
pub const VK_SUBTRACT: u32 = 0x6D;
pub const VK_F1: u32 = 0x70;
pub const VK_F24: u32 = 0x87;
pub const VK_OEM_PLUS: u32 = 0xBB;
pub const VK_OEM_MINUS: u32 = 0xBD;

// Win32 WMSZ_* resize edge constants (for WM_SYSCOMMAND + SC_SIZE)
pub const WMSZ_LEFT: usize = 1;
pub const WMSZ_RIGHT: usize = 2;
pub const WMSZ_TOP: usize = 3;
pub const WMSZ_TOPLEFT: usize = 4;
pub const WMSZ_TOPRIGHT: usize = 5;
pub const WMSZ_BOTTOM: usize = 6;
pub const WMSZ_BOTTOMLEFT: usize = 7;
pub const WMSZ_BOTTOMRIGHT: usize = 8;

/// Standard Windows DPI baseline (`100%` scale = `96 DPI`).
pub const USER_DEFAULT_SCREEN_DPI: u32 = 96;

/// Standard Win32 mouse wheel notch increment (`WHEEL_DELTA`).
pub const WHEEL_DELTA: f32 = 120.0;

/// Logical pixels scrolled per discrete wheel notch (matches Linux Wayland scroll feel).
pub const PIXELS_PER_WHEEL_NOTCH: f32 = 36.0;

/// Encodes a Rust UTF-8 string into a NUL-terminated UTF-16 buffer for Win32 `*W` APIs.
pub fn to_wide_null(s: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = Vec::with_capacity(s.len() + 1);
    wide.extend(s.encode_utf16());
    wide.push(0);
    wide
}

/// Decodes a NUL-terminated (or bounded) UTF-16 slice from Win32 `*W` APIs into UTF-8.
pub fn from_wide_null(buf: &[u16]) -> String {
    let end = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Converts a Win32 DPI value into a logical-to-physical scale factor (`96 -> 1.0`, `144 -> 1.5`).
#[inline]
pub fn dpi_to_scale(dpi: u32) -> f32 {
    if dpi == 0 {
        1.0
    } else {
        (dpi as f32 / USER_DEFAULT_SCREEN_DPI as f32).clamp(0.5, 8.0)
    }
}

/// Converts raw Win32 `WM_MOUSEWHEEL` vertical delta into `iney` scroll delta (`+` = scroll down).
#[inline]
pub fn vertical_wheel_to_scroll(raw_delta: i16) -> f32 {
    -(f32::from(raw_delta) / WHEEL_DELTA) * PIXELS_PER_WHEEL_NOTCH
}

/// Converts raw Win32 `WM_MOUSEHWHEEL` horizontal delta into `iney` scroll delta (`+` = scroll right).
#[inline]
pub fn horizontal_wheel_to_scroll(raw_delta: i16) -> f32 {
    (f32::from(raw_delta) / WHEEL_DELTA) * PIXELS_PER_WHEEL_NOTCH
}

/// Maps `xdg_toplevel::resize_edge` bitmask (`1=top, 2=bottom, 4=left, 8=right`) to Win32 `WMSZ_*`.
#[inline]
pub const fn edges_to_wmsz(edges: u32) -> Option<usize> {
    match edges {
        1 => Some(WMSZ_TOP),
        2 => Some(WMSZ_BOTTOM),
        4 => Some(WMSZ_LEFT),
        5 => Some(WMSZ_TOPLEFT),
        6 => Some(WMSZ_BOTTOMLEFT),
        8 => Some(WMSZ_RIGHT),
        9 => Some(WMSZ_TOPRIGHT),
        10 => Some(WMSZ_BOTTOMRIGHT),
        _ => None,
    }
}

/// Translates a Win32 Virtual-Key code into an `iney` semantic [`Key`].
///
/// - Navigation, editing, and function keys (`F1..=F24`) are always mapped.
/// - `VK_SPACE` maps to [`Key::Space`].
/// - ASCII alphanumeric virtual keys (`0-9`, `A-Z`) map to layout-independent lowercase
///   [`Key::Character`] when a shortcut modifier (`Ctrl`/`Alt`/`Super`) is held, ensuring
///   `Ctrl+C`/`Ctrl+V`/`Ctrl+A`/`Ctrl+Z` work reliably even on non-Latin (e.g. Cyrillic) layouts.
/// - Plain printable keys without shortcut modifiers return `None` here because Win32 delivers
///   their exact localized Unicode character via `WM_CHAR`.
pub fn vk_to_key(vk: u32, modifiers: Modifiers) -> Option<Key> {
    match vk {
        VK_RETURN => Some(Key::Enter),
        VK_TAB => Some(Key::Tab),
        VK_BACK => Some(Key::Backspace),
        VK_DELETE => Some(Key::Delete),
        VK_ESCAPE => Some(Key::Escape),
        VK_SPACE => Some(Key::Space),
        VK_UP => Some(Key::ArrowUp),
        VK_DOWN => Some(Key::ArrowDown),
        VK_LEFT => Some(Key::ArrowLeft),
        VK_RIGHT => Some(Key::ArrowRight),
        VK_HOME => Some(Key::Home),
        VK_END => Some(Key::End),
        VK_PRIOR => Some(Key::PageUp),
        VK_NEXT => Some(Key::PageDown),
        VK_F1..=VK_F24 => Some(Key::F((vk - VK_F1 + 1) as u8)),
        0x30..=0x39 if modifiers.ctrl || modifiers.alt || modifiers.super_key => {
            Some(Key::Character((vk as u8) as char))
        }
        0x41..=0x5A if modifiers.ctrl || modifiers.alt || modifiers.super_key => {
            let lower = (vk as u8).to_ascii_lowercase() as char;
            Some(Key::Character(lower))
        }
        VK_OEM_PLUS if modifiers.ctrl || modifiers.alt || modifiers.super_key => {
            Some(Key::Character('='))
        }
        VK_OEM_MINUS | VK_SUBTRACT if modifiers.ctrl || modifiers.alt || modifiers.super_key => {
            Some(Key::Character('-'))
        }
        VK_ADD if modifiers.ctrl || modifiers.alt || modifiers.super_key => {
            Some(Key::Character('+'))
        }
        VK_NUMPAD0 if modifiers.ctrl || modifiers.alt || modifiers.super_key => {
            Some(Key::Character('0'))
        }
        _ => None,
    }
}

/// Stateful UTF-16 decoder for Win32 `WM_CHAR` code units (handles BMP + surrogate pairs such as emoji).
///
/// Uses `Option<NonZeroU16>` (`2 B` vs `4 B`) because valid UTF-16 high surrogates (`0xD800..=0xDBFF`)
/// are strictly non-zero.
#[derive(Debug, Default, Clone, Copy)]
pub struct Utf16SurrogateDecoder {
    high_surrogate: Option<NonZeroU16>,
}

const _: () = {
    assert!(size_of::<Utf16SurrogateDecoder>() == 2);
};

impl Utf16SurrogateDecoder {
    /// Clears any unpaired pending high surrogate (call on focus loss).
    pub const fn reset(&mut self) {
        self.high_surrogate = None;
    }

    /// Feeds one UTF-16 code unit from `WM_CHAR`, returning a decoded printable Unicode scalar
    /// value when complete.
    ///
    /// Filters out ASCII control characters (`< 0x20`, `0x7F`) and `' '` (`0x20`, already
    /// delivered by `VK_SPACE` on `WM_KEYDOWN`).
    pub fn push(&mut self, unit: u16) -> Option<char> {
        if (0xD800..=0xDBFF).contains(&unit) {
            self.high_surrogate = NonZeroU16::new(unit);
            return None;
        }
        if (0xDC00..=0xDFFF).contains(&unit) {
            let hi = self.high_surrogate.take()?.get();
            let code_point = 0x10000 + ((u32::from(hi - 0xD800) << 10) | u32::from(unit - 0xDC00));
            return char::from_u32(code_point);
        }
        self.high_surrogate = None;
        let ch = char::from_u32(u32::from(unit))?;
        if ch.is_control() || ch == ' ' {
            None
        } else {
            Some(ch)
        }
    }
}

/// Normalizes Windows clipboard `\r\n` line endings into `\n`.
pub fn normalize_clipboard_in(raw: &str) -> String {
    raw.replace("\r\n", "\n")
}

/// Normalizes `\n` line endings into Windows `\r\n` for native Win32 clipboard interop.
pub fn normalize_clipboard_out(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    let mut prev_cr = false;
    for ch in raw.chars() {
        if ch == '\n' && !prev_cr {
            out.push('\r');
        }
        out.push(ch);
        prev_cr = ch == '\r';
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vk_mapping_handles_navigation_f_keys_and_layout_independent_shortcuts() {
        let none = Modifiers::default();
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };

        assert_eq!(vk_to_key(VK_RETURN, none), Some(Key::Enter));
        assert_eq!(vk_to_key(VK_SPACE, none), Some(Key::Space));
        assert_eq!(vk_to_key(VK_F1, none), Some(Key::F(1)));
        assert_eq!(vk_to_key(VK_F1 + 11, none), Some(Key::F(12)));
        assert_eq!(vk_to_key(0x43, none), None); // 'C' without Ctrl comes via WM_CHAR
        assert_eq!(vk_to_key(0x43, ctrl), Some(Key::Character('c')));
        assert_eq!(vk_to_key(0x56, ctrl), Some(Key::Character('v')));
        assert_eq!(vk_to_key(0x31, ctrl), Some(Key::Character('1')));
    }

    #[test]
    fn utf16_surrogate_decoder_handles_cyrillic_emoji_and_filters_controls() {
        let mut dec = Utf16SurrogateDecoder::default();
        assert_eq!(dec.push(0x0003), None); // Ctrl+C control code ignored
        assert_eq!(dec.push(0x0020), None); // Space handled via VK_SPACE
        assert_eq!(dec.push('П' as u16), Some('П'));

        // 🚀 (U+1F680) = surrogate pair 0xD83D, 0xDE80
        assert_eq!(dec.push(0xD83D), None);
        assert_eq!(dec.push(0xDE80), Some('🚀'));

        // Unpaired low surrogate is cleanly ignored.
        assert_eq!(dec.push(0xDE80), None);
    }

    #[test]
    fn wide_string_dpi_wheel_edges_and_clipboard_newlines_work() {
        let w = to_wide_null("Привет 🚀");
        assert_eq!(*w.last().expect("nul"), 0);
        assert_eq!(from_wide_null(&w), "Привет 🚀");

        assert!((dpi_to_scale(96) - 1.0).abs() < 1e-6);
        assert!((dpi_to_scale(144) - 1.5).abs() < 1e-6);
        assert!((dpi_to_scale(192) - 2.0).abs() < 1e-6);

        assert!((vertical_wheel_to_scroll(-120) - 36.0).abs() < 1e-4);
        assert!((horizontal_wheel_to_scroll(120) - 36.0).abs() < 1e-4);

        assert_eq!(edges_to_wmsz(1), Some(WMSZ_TOP));
        assert_eq!(edges_to_wmsz(10), Some(WMSZ_BOTTOMRIGHT));
        assert_eq!(edges_to_wmsz(0), None);

        assert_eq!(normalize_clipboard_in("a\r\nb\r\nc"), "a\nb\nc");
        assert_eq!(normalize_clipboard_out("a\nb\r\nc"), "a\r\nb\r\nc");
    }
}
