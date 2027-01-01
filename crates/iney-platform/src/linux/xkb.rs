//! Dynamic `dlopen("libxkbcommon.so.0")` keyboard layout & UTF-8 translation loader.
//!
//! Zero compile-time C linkage; seamlessly handles multi-layout keymaps (e.g., EN/RU),
//! dead keys, compose modifiers, and evdev -> logical `Key` mapping.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::fd::RawFd;
use std::ptr;

use crate::{Key, Modifiers};

const XKB_CONTEXT_NO_FLAGS: u32 = 0;
const XKB_KEYMAP_FORMAT_TEXT_V1: u32 = 1;
const XKB_KEYMAP_COMPILE_NO_FLAGS: u32 = 0;
const XKB_STATE_MODS_EFFECTIVE: u32 = 1 << 3;

type FnContextNew = unsafe extern "C" fn(flags: u32) -> *mut c_void;
type FnContextUnref = unsafe extern "C" fn(ctx: *mut c_void);
type FnKeymapNewFromString = unsafe extern "C" fn(
    ctx: *mut c_void,
    string: *const c_char,
    format: u32,
    flags: u32,
) -> *mut c_void;
type FnKeymapUnref = unsafe extern "C" fn(keymap: *mut c_void);
type FnStateNew = unsafe extern "C" fn(keymap: *mut c_void) -> *mut c_void;
type FnStateUnref = unsafe extern "C" fn(state: *mut c_void);
type FnStateUpdateMask = unsafe extern "C" fn(
    state: *mut c_void,
    depressed_mods: u32,
    latched_mods: u32,
    locked_mods: u32,
    depressed_layout: u32,
    latched_layout: u32,
    locked_layout: u32,
) -> u32;
type FnStateKeyGetOneSym = unsafe extern "C" fn(state: *mut c_void, key: u32) -> u32;
type FnStateKeyGetUtf8 =
    unsafe extern "C" fn(state: *mut c_void, key: u32, buffer: *mut c_char, size: usize) -> c_int;
type FnStateModNameIsActive =
    unsafe extern "C" fn(state: *mut c_void, name: *const c_char, kind: u32) -> c_int;

/// Runtime handle to dynamically loaded `libxkbcommon.so.0`.
pub struct XkbState {
    lib: *mut c_void,
    ctx: *mut c_void,
    keymap: *mut c_void,
    state: *mut c_void,
    fn_context_unref: FnContextUnref,
    fn_keymap_new_from_string: FnKeymapNewFromString,
    fn_keymap_unref: FnKeymapUnref,
    fn_state_new: FnStateNew,
    fn_state_unref: FnStateUnref,
    fn_state_update_mask: FnStateUpdateMask,
    fn_state_key_get_one_sym: FnStateKeyGetOneSym,
    fn_state_key_get_utf8: FnStateKeyGetUtf8,
    fn_state_mod_name_is_active: FnStateModNameIsActive,
    cached_modifiers: Modifiers,
}

impl std::fmt::Debug for XkbState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("XkbState")
            .field("has_keymap", &(!self.keymap.is_null()))
            .finish_non_exhaustive()
    }
}

unsafe fn load_sym<T: Copy>(lib: *mut c_void, name: &CStr) -> Option<T> {
    // SAFETY: `lib` is a valid dlopen handle and `name` is a NUL-terminated C string.
    let ptr = unsafe { libc::dlsym(lib, name.as_ptr()) };
    if ptr.is_null() {
        None
    } else {
        // SAFETY: caller guarantees symbol matches function pointer signature `T`.
        Some(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&ptr) })
    }
}

impl XkbState {
    /// Dynamically loads `libxkbcommon.so.0` and creates an `xkb_context`.
    pub fn load() -> Option<Self> {
        let soname = CString::new("libxkbcommon.so.0").ok()?;
        // SAFETY: dlopen standard shared library on Linux.
        let lib = unsafe { libc::dlopen(soname.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            return None;
        }

        // SAFETY: loading documented libxkbcommon C ABI entry points.
        let res = unsafe {
            let fn_context_new: FnContextNew = load_sym(lib, c"xkb_context_new")?;
            let fn_context_unref: FnContextUnref = load_sym(lib, c"xkb_context_unref")?;
            let fn_keymap_new_from_string: FnKeymapNewFromString =
                load_sym(lib, c"xkb_keymap_new_from_string")?;
            let fn_keymap_unref: FnKeymapUnref = load_sym(lib, c"xkb_keymap_unref")?;
            let fn_state_new: FnStateNew = load_sym(lib, c"xkb_state_new")?;
            let fn_state_unref: FnStateUnref = load_sym(lib, c"xkb_state_unref")?;
            let fn_state_update_mask: FnStateUpdateMask = load_sym(lib, c"xkb_state_update_mask")?;
            let fn_state_key_get_one_sym: FnStateKeyGetOneSym =
                load_sym(lib, c"xkb_state_key_get_one_sym")?;
            let fn_state_key_get_utf8: FnStateKeyGetUtf8 =
                load_sym(lib, c"xkb_state_key_get_utf8")?;
            let fn_state_mod_name_is_active: FnStateModNameIsActive =
                load_sym(lib, c"xkb_state_mod_name_is_active")?;

            let ctx = fn_context_new(XKB_CONTEXT_NO_FLAGS);
            if ctx.is_null() {
                libc::dlclose(lib);
                return None;
            }
            Some(Self {
                lib,
                ctx,
                keymap: ptr::null_mut(),
                state: ptr::null_mut(),
                fn_context_unref,
                fn_keymap_new_from_string,
                fn_keymap_unref,
                fn_state_new,
                fn_state_unref,
                fn_state_update_mask,
                fn_state_key_get_one_sym,
                fn_state_key_get_utf8,
                fn_state_mod_name_is_active,
                cached_modifiers: Modifiers::default(),
            })
        };
        if res.is_none() {
            // SAFETY: dlclose library if any symbol failed to resolve.
            unsafe { libc::dlclose(lib) };
        }
        res
    }

    /// Loads a Wayland `wl_keyboard::keymap` shared-memory fd into xkbcommon.
    pub fn load_keymap_fd(&mut self, fd: RawFd, size: usize) -> bool {
        if size == 0 {
            return false;
        }
        // SAFETY: mapping read-only Wayland keymap fd for the duration of keymap compilation.
        let mapped = unsafe {
            libc::mmap(
                ptr::null_mut(),
                size,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                fd,
                0,
            )
        };
        if mapped == libc::MAP_FAILED {
            return false;
        }

        // SAFETY: Wayland guarantees `keymap` is NUL-terminated UTF-8 text of length `size`.
        let keymap = unsafe {
            (self.fn_keymap_new_from_string)(
                self.ctx,
                mapped.cast::<c_char>(),
                XKB_KEYMAP_FORMAT_TEXT_V1,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            )
        };
        // SAFETY: unmapping temporary keymap view.
        unsafe { libc::munmap(mapped, size) };

        if keymap.is_null() {
            return false;
        }

        // SAFETY: valid compiled keymap pointer.
        let state = unsafe { (self.fn_state_new)(keymap) };
        if state.is_null() {
            // SAFETY: freeing unused keymap on state creation failure.
            unsafe { (self.fn_keymap_unref)(keymap) };
            return false;
        }

        // SAFETY: releasing previous state/keymap if present.
        unsafe {
            if !self.state.is_null() {
                (self.fn_state_unref)(self.state);
            }
            if !self.keymap.is_null() {
                (self.fn_keymap_unref)(self.keymap);
            }
        }
        self.keymap = keymap;
        self.state = state;
        self.cached_modifiers = self.query_modifiers();
        true
    }

    /// Applies `wl_keyboard::modifiers` update from the Wayland compositor.
    pub fn update_modifiers(&mut self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if self.state.is_null() {
            return;
        }
        // SAFETY: `self.state` is a live xkb_state pointer.
        unsafe {
            (self.fn_state_update_mask)(self.state, depressed, latched, locked, 0, 0, group);
        }
        self.cached_modifiers = self.query_modifiers();
    }

    fn query_modifiers(&self) -> Modifiers {
        if self.state.is_null() {
            return Modifiers::default();
        }
        // SAFETY: `self.state` is valid and modifier names are NUL-terminated.
        unsafe {
            let active = |name: &CStr| {
                (self.fn_state_mod_name_is_active)(
                    self.state,
                    name.as_ptr(),
                    XKB_STATE_MODS_EFFECTIVE,
                ) == 1
            };
            Modifiers {
                shift: active(c"Shift"),
                ctrl: active(c"Control"),
                alt: active(c"Mod1"),
                super_key: active(c"Mod4"),
            }
        }
    }

    #[inline]
    pub const fn modifiers(&self) -> Modifiers {
        self.cached_modifiers
    }

    /// Translates a Wayland evdev scancode (`key`) into `(Key, Option<String>)`.
    /// Wayland evdev keycodes are offset by `+8` in XKB.
    /// Pass `want_text = false` on key-up events to skip UTF-8 FFI extraction and `String` allocation.
    pub fn translate_key(&self, evdev_key: u32, want_text: bool) -> (Key, Option<String>) {
        if self.state.is_null() {
            return (Key::Unknown(evdev_key), None);
        }
        let xkb_code = evdev_key + 8;
        // SAFETY: `self.state` is valid.
        let sym = unsafe { (self.fn_state_key_get_one_sym)(self.state, xkb_code) };
        let mods = self.cached_modifiers;

        let text = if want_text && !mods.ctrl && !mods.alt && !mods.super_key {
            let mut buf = [0_u8; 32];
            // SAFETY: passing writable 32-byte buffer to xkb_state_key_get_utf8.
            let len = unsafe {
                (self.fn_state_key_get_utf8)(
                    self.state,
                    xkb_code,
                    buf.as_mut_ptr().cast::<c_char>(),
                    buf.len(),
                )
            };
            if len > 0 {
                let slice = &buf[..(len as usize).min(buf.len() - 1)];
                std::str::from_utf8(slice)
                    .ok()
                    .filter(|s| !s.is_empty() && !s.chars().all(char::is_control))
                    .map(ToOwned::to_owned)
            } else {
                None
            }
        } else {
            None
        };

        let mut key = keysym_to_key(sym, text.as_deref());
        // Ensure Ctrl/Alt/Super shortcuts (Ctrl+C, Ctrl+V, Ctrl+X, Ctrl+A, Ctrl+Z, Ctrl+Y)
        // resolve to canonical Latin letters even when a non-Latin layout (e.g. Russian) is active.
        if (mods.ctrl || mods.alt || mods.super_key)
            && !matches!(
                key,
                Key::Backspace
                    | Key::Tab
                    | Key::Enter
                    | Key::Escape
                    | Key::Space
                    | Key::Delete
                    | Key::Home
                    | Key::End
                    | Key::PageUp
                    | Key::PageDown
                    | Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::F(_)
            )
            && let Some(latin) = evdev_to_latin_shortcut(evdev_key)
        {
            key = Key::Character(latin);
        }
        (key, text)
    }
}

/// Maps physical Linux evdev keycodes to canonical Latin/symbol characters for layout-independent shortcuts.
pub fn evdev_to_latin_shortcut(evdev_key: u32) -> Option<char> {
    match evdev_key {
        2 => Some('1'),
        3 => Some('2'),
        4 => Some('3'),
        5 => Some('4'),
        6 => Some('5'),
        7 => Some('6'),
        8 => Some('7'),
        9 => Some('8'),
        10 => Some('9'),
        11 | 82 => Some('0'),
        12 | 74 => Some('-'),
        13 => Some('='),
        78 => Some('+'),
        16 => Some('q'),
        17 => Some('w'),
        18 => Some('e'),
        19 => Some('r'),
        20 => Some('t'),
        21 => Some('y'),
        22 => Some('u'),
        23 => Some('i'),
        24 => Some('o'),
        25 => Some('p'),
        26 => Some('['),
        27 => Some(']'),
        30 => Some('a'),
        31 => Some('s'),
        32 => Some('d'),
        33 => Some('f'),
        34 => Some('g'),
        35 => Some('h'),
        36 => Some('j'),
        37 => Some('k'),
        38 => Some('l'),
        39 => Some(';'),
        40 => Some('\''),
        41 => Some('`'),
        43 => Some('\\'),
        44 => Some('z'),
        45 => Some('x'),
        46 => Some('c'),
        47 => Some('v'),
        48 => Some('b'),
        49 => Some('n'),
        50 => Some('m'),
        51 => Some(','),
        52 => Some('.'),
        53 => Some('/'),
        _ => None,
    }
}

impl Drop for XkbState {
    fn drop(&mut self) {
        // SAFETY: freeing owned xkb objects before closing shared library handle.
        unsafe {
            if !self.state.is_null() {
                (self.fn_state_unref)(self.state);
            }
            if !self.keymap.is_null() {
                (self.fn_keymap_unref)(self.keymap);
            }
            if !self.ctx.is_null() {
                (self.fn_context_unref)(self.ctx);
            }
            if !self.lib.is_null() {
                libc::dlclose(self.lib);
            }
        }
    }
}

fn keysym_to_key(sym: u32, text: Option<&str>) -> Key {
    match sym {
        0xFF08 => Key::Backspace,
        0xFF09 | 0xFE20 => Key::Tab,
        0xFF0D | 0xFF8D => Key::Enter,
        0xFF1B => Key::Escape,
        0x0020 => Key::Space,
        0xFFFF => Key::Delete,
        0xFF50 => Key::Home,
        0xFF51 => Key::ArrowLeft,
        0xFF52 => Key::ArrowUp,
        0xFF53 => Key::ArrowRight,
        0xFF54 => Key::ArrowDown,
        0xFF55 => Key::PageUp,
        0xFF56 => Key::PageDown,
        0xFF57 => Key::End,
        0xFFAB => Key::Character('+'),
        0xFFAD => Key::Character('-'),
        0xFFB0 => Key::Character('0'),
        0xFFBE..=0xFFC9 => Key::F((sym - 0xFFBE + 1) as u8),
        _ => {
            if let Some(ch) = text.and_then(|s| s.chars().next()) {
                Key::Character(ch)
            } else if (0x0021..=0x007E).contains(&sym) {
                char::from_u32(sym).map_or(Key::Unknown(sym), Key::Character)
            } else {
                Key::Unknown(sym)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::evdev_to_latin_shortcut;

    #[test]
    fn evdev_shortcut_mapping_covers_editing_keys_for_non_latin_layouts() {
        assert_eq!(evdev_to_latin_shortcut(30), Some('a'));
        assert_eq!(evdev_to_latin_shortcut(46), Some('c'));
        assert_eq!(evdev_to_latin_shortcut(47), Some('v'));
        assert_eq!(evdev_to_latin_shortcut(45), Some('x'));
        assert_eq!(evdev_to_latin_shortcut(44), Some('z'));
        assert_eq!(evdev_to_latin_shortcut(21), Some('y'));
        assert_eq!(evdev_to_latin_shortcut(11), Some('0'));
        assert_eq!(evdev_to_latin_shortcut(12), Some('-'));
        assert_eq!(evdev_to_latin_shortcut(13), Some('='));
        assert_eq!(evdev_to_latin_shortcut(78), Some('+'));
        assert_eq!(evdev_to_latin_shortcut(1), None);
    }
}
