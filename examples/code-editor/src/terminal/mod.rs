//! Multi-tab integrated terminal controller (`TerminalManager`, `TerminalTab`) + VT100/xterm
//! emulator and Linux PTY session lifecycle.

#[cfg(target_os = "linux")]
pub mod pty_linux;
pub mod view;
#[cfg(any(target_os = "linux", test))]
pub mod vt;

#[cfg(target_os = "linux")]
use std::cell::{Cell, RefCell};
#[cfg(target_os = "linux")]
use std::path::Path;
#[cfg(target_os = "linux")]
use std::rc::Rc;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex};

use iney::prelude::*;

#[cfg(target_os = "linux")]
use pty_linux::{PtyBackend, spawn_pty};
#[cfg(target_os = "linux")]
use vt::TerminalScreen;

#[cfg(target_os = "linux")]
const DEFAULT_COLS: usize = 96;
#[cfg(target_os = "linux")]
const DEFAULT_ROWS: usize = 16;

/// One interactive terminal session tab inside the bottom IDE panel.
#[cfg(target_os = "linux")]
pub struct TerminalTab {
    pub id: u64,
    pub base_title: String,
    pub screen: Arc<Mutex<TerminalScreen>>,
    pub revision: Signal<u64>,
    pub exited: Signal<bool>,
    pub error: Signal<Option<String>>,
    pub focus: FocusHandle,
    backend: RefCell<Option<PtyBackend>>,
    suppress_next_paste: Cell<bool>,
}

#[cfg(target_os = "linux")]
impl std::fmt::Debug for TerminalTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalTab")
            .field("id", &self.id)
            .field("base_title", &self.base_title)
            .field("exited", &self.exited.get_untracked())
            .finish_non_exhaustive()
    }
}

#[cfg(target_os = "linux")]
impl TerminalTab {
    fn spawn_in_scope(
        owner_scope: ScopeId,
        id: u64,
        shell_override: Option<&str>,
        cwd: Option<&Path>,
        cols: usize,
        rows: usize,
    ) -> Rc<Self> {
        with_scope(owner_scope, || {
            let cols = cols.clamp(10, 400);
            let rows = rows.clamp(4, 120);
            let screen = Arc::new(Mutex::new(TerminalScreen::new(cols, rows)));
            let revision = create_signal(1_u64);
            let exited = create_signal(false);
            let error = create_signal(None::<String>);
            let rev_tx = revision.sender();
            let exited_tx = exited.sender();

            let (backend, base_title) = match spawn_pty(
                shell_override,
                cwd,
                cols as u16,
                rows as u16,
                Arc::clone(&screen),
                rev_tx,
                exited_tx,
            ) {
                Ok(pty) => {
                    let name = pty.shell_name().to_owned();
                    (Some(pty), name)
                }
                Err(err) => {
                    error.set(Some(err.to_string()));
                    exited.set(true);
                    (None, String::from("terminal"))
                }
            };

            Rc::new(Self {
                id,
                base_title,
                screen,
                revision,
                exited,
                error,
                focus: FocusHandle::new(),
                backend: RefCell::new(backend),
                suppress_next_paste: Cell::new(false),
            })
        })
    }

    /// Returns the dynamic OSC window title if set by the shell, otherwise the shell name.
    #[must_use]
    pub fn display_title(&self) -> String {
        if let Ok(scr) = self.screen.lock() {
            let title = scr.title();
            if !title.is_empty() {
                return title.to_owned();
            }
        }
        self.base_title.clone()
    }

    pub fn write_bytes(&self, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        if let Ok(mut scr) = self.screen.lock()
            && scr.scroll_offset() > 0
        {
            scr.reset_scroll();
            self.revision.update(|r| *r = r.wrapping_add(1));
        }
        if let Some(pty) = self.backend.borrow().as_ref() {
            let _ = pty.write_bytes(data);
        }
    }

    pub fn resize(&self, cols: usize, rows: usize) {
        let cols = cols.clamp(10, 400);
        let rows = rows.clamp(4, 120);
        let changed = if let Ok(mut scr) = self.screen.lock() {
            if scr.cols() == cols && scr.rows() == rows {
                false
            } else {
                scr.resize(cols, rows);
                true
            }
        } else {
            false
        };
        if changed {
            if let Some(pty) = self.backend.borrow().as_ref() {
                pty.resize(cols as u16, rows as u16);
            }
            self.revision.update(|r| *r = r.wrapping_add(1));
        }
    }

    pub fn scroll_wheel(&self, delta_lines: isize) {
        if let Ok(mut scr) = self.screen.lock() {
            let before = scr.scroll_offset();
            scr.scroll_by(delta_lines);
            if scr.scroll_offset() != before {
                self.revision.update(|r| *r = r.wrapping_add(1));
            }
        }
    }

    pub fn clear(&self) {
        if let Ok(mut scr) = self.screen.lock() {
            scr.clear_all();
        }
        self.write_bytes(b"\x0c");
        self.revision.update(|r| *r = r.wrapping_add(1));
    }

    #[must_use]
    pub fn visible_plain_text(&self) -> String {
        self.screen
            .lock()
            .map(|scr| scr.visible_plain_text())
            .unwrap_or_default()
    }

    /// Translates an `iney` keyboard event into ANSI/xterm bytes written to the PTY.
    pub fn handle_key_event(&self, ev: &KeyEvent<'_>, kctx: &mut KeyContext) -> bool {
        let mods = ev.modifiers;
        // Let IDE-level panel/tab/palette shortcuts bubble out naturally.
        if mods.ctrl && !mods.alt {
            match ev.key {
                Key::Character('`') => return false,
                Key::Character('j' | 'J' | '1'..='9') if !mods.shift => return false,
                Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight if !mods.shift => {
                    return false;
                }
                Key::Character('p' | 'P') if mods.shift => return false,
                Key::Character('c' | 'C') if mods.shift => {
                    let clip = self.visible_plain_text();
                    if !clip.is_empty() {
                        kctx.set_clipboard(clip);
                    }
                    return true;
                }
                Key::Character('v' | 'V') if mods.shift => {
                    self.suppress_next_paste.set(false);
                    if let Some(clip) = ev.clipboard_in {
                        let _ = self.handle_paste(clip);
                    }
                    return true;
                }
                Key::Character('v' | 'V') if !mods.shift => {
                    // Send raw Ctrl+V (0x16) to shell and ignore speculative Wayland async paste.
                    self.suppress_next_paste.set(true);
                    self.write_bytes(&[0x16]);
                    return true;
                }
                _ => {}
            }
        }

        let app_keys = self.screen.lock().is_ok_and(|scr| scr.app_cursor_keys());

        if let Some(bytes) = encode_key_to_pty(ev.key, mods, ev.text, app_keys) {
            self.write_bytes(&bytes);
            return true;
        }
        false
    }

    pub fn handle_paste(&self, text: &str) -> bool {
        if self.suppress_next_paste.replace(false) || text.is_empty() {
            return false;
        }
        let bracketed = self.screen.lock().is_ok_and(|scr| scr.bracketed_paste());
        if bracketed {
            let mut out = Vec::with_capacity(text.len() + 12);
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(text.as_bytes());
            out.extend_from_slice(b"\x1b[201~");
            self.write_bytes(&out);
        } else {
            self.write_bytes(text.as_bytes());
        }
        true
    }
}

/// Manages multiple concurrent interactive terminal tabs inside the bottom IDE panel.
#[cfg(target_os = "linux")]
#[derive(Clone)]
pub struct TerminalManager {
    owner_scope: ScopeId,
    next_id: Rc<Cell<u64>>,
    last_size: Rc<Cell<(usize, usize)>>,
    tabs: Rc<RefCell<Vec<Rc<TerminalTab>>>>,
    pub active_id: Signal<Option<u64>>,
    pub tabs_version: Signal<u64>,
}

#[cfg(target_os = "linux")]
impl std::fmt::Debug for TerminalManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalManager")
            .field("tab_count", &self.tabs.borrow().len())
            .field("active_id", &self.active_id.get_untracked())
            .finish_non_exhaustive()
    }
}

#[cfg(target_os = "linux")]
impl TerminalManager {
    #[must_use]
    pub fn new(owner_scope: ScopeId) -> Self {
        with_scope(owner_scope, || Self {
            owner_scope,
            next_id: Rc::new(Cell::new(1)),
            last_size: Rc::new(Cell::new((DEFAULT_COLS, DEFAULT_ROWS))),
            tabs: Rc::new(RefCell::new(Vec::new())),
            active_id: create_signal(None),
            tabs_version: create_signal(1),
        })
    }

    pub fn record_viewport_size(&self, cols: usize, rows: usize) {
        self.last_size
            .set((cols.clamp(10, 400), rows.clamp(4, 120)));
    }

    /// Lazily ensures at least one terminal tab exists (called when the user opens Terminal tab).
    pub fn ensure_tab(&self, cwd: Option<&Path>) -> Rc<TerminalTab> {
        if let Some(active) = self.active_tab() {
            return active;
        }
        self.new_tab(cwd)
    }

    pub fn new_tab(&self, cwd: Option<&Path>) -> Rc<TerminalTab> {
        self.new_tab_with_shell(None, cwd)
    }

    pub fn new_tab_with_shell(
        &self,
        shell_override: Option<&str>,
        cwd: Option<&Path>,
    ) -> Rc<TerminalTab> {
        let id = self.next_id.get();
        self.next_id.set(id.wrapping_add(1).max(1));
        let (cols, rows) = self.last_size.get();
        let tab =
            TerminalTab::spawn_in_scope(self.owner_scope, id, shell_override, cwd, cols, rows);
        self.tabs.borrow_mut().push(Rc::clone(&tab));
        batch(|| {
            self.active_id.set(Some(id));
            self.tabs_version.update(|v| *v = v.wrapping_add(1));
        });
        tab.focus.focus();
        tab
    }

    pub fn select_tab(&self, id: u64) {
        let found = self.tabs.borrow().iter().find(|t| t.id == id).cloned();
        if let Some(tab) = found {
            self.active_id.set(Some(id));
            tab.focus.focus();
        }
    }

    pub fn close_tab(&self, id: u64) {
        let (removed, next_active) = {
            let mut tabs = self.tabs.borrow_mut();
            let pos = tabs.iter().position(|t| t.id == id);
            let removed = pos.map(|idx| tabs.remove(idx));
            let next_active = if self.active_id.get_untracked() == Some(id) {
                pos.and_then(|idx| {
                    tabs.get(idx)
                        .or_else(|| idx.checked_sub(1).and_then(|p| tabs.get(p)))
                        .map(|t| t.id)
                })
            } else {
                self.active_id.get_untracked()
            };
            (removed, next_active)
        };
        // Drop the removed tab outside the RefCell borrow so PtyBackend::drop kills cleanly.
        drop(removed);
        batch(|| {
            self.active_id.set(next_active);
            self.tabs_version.update(|v| *v = v.wrapping_add(1));
        });
        self.focus_active();
    }

    #[must_use]
    pub fn active_tab(&self) -> Option<Rc<TerminalTab>> {
        let active = self.active_id.get_untracked()?;
        self.tabs.borrow().iter().find(|t| t.id == active).cloned()
    }

    #[must_use]
    pub fn tabs_snapshot(&self) -> Vec<Rc<TerminalTab>> {
        self.tabs.borrow().clone()
    }

    pub fn focus_active(&self) {
        if let Some(tab) = self.active_tab() {
            tab.focus.focus();
        }
    }
}

#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone)]
pub struct TerminalManager;

#[cfg(not(target_os = "linux"))]
impl TerminalManager {
    #[must_use]
    pub const fn new(_owner_scope: ScopeId) -> Self {
        Self
    }

    #[allow(clippy::unused_self)]
    pub const fn focus_active(&self) {}
}

#[cfg(target_os = "linux")]
fn csi_modifier_code(mods: Modifiers) -> Option<u8> {
    let mut code = 1_u8;
    if mods.shift {
        code += 1;
    }
    if mods.alt {
        code += 2;
    }
    if mods.ctrl {
        code += 4;
    }
    (code > 1).then_some(code)
}

#[cfg(target_os = "linux")]
fn encode_cursor_key(letter: u8, mods: Modifiers, app_keys: bool) -> Vec<u8> {
    if let Some(m) = csi_modifier_code(mods) {
        format!("\x1b[1;{m}{}", char::from(letter)).into_bytes()
    } else if app_keys {
        vec![0x1B, b'O', letter]
    } else {
        vec![0x1B, b'[', letter]
    }
}

#[cfg(target_os = "linux")]
fn encode_tilde_key(num: u8, mods: Modifiers) -> Vec<u8> {
    if let Some(m) = csi_modifier_code(mods) {
        format!("\x1b[{num};{m}~").into_bytes()
    } else {
        format!("\x1b[{num}~").into_bytes()
    }
}

#[cfg(target_os = "linux")]
fn encode_key_to_pty(
    key: Key,
    mods: Modifiers,
    text: Option<&str>,
    app_keys: bool,
) -> Option<Vec<u8>> {
    match key {
        Key::Enter => Some(vec![b'\r']),
        Key::Backspace => {
            if mods.alt {
                Some(vec![0x1B, 0x7F])
            } else if mods.ctrl {
                Some(vec![0x08])
            } else {
                Some(vec![0x7F])
            }
        }
        Key::Tab => {
            if mods.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(vec![b'\t'])
            }
        }
        Key::Escape => Some(vec![0x1B]),
        Key::Space => {
            if mods.ctrl {
                Some(vec![0x00])
            } else if mods.alt {
                Some(vec![0x1B, b' '])
            } else {
                Some(vec![b' '])
            }
        }
        Key::ArrowUp => Some(encode_cursor_key(b'A', mods, app_keys)),
        Key::ArrowDown => Some(encode_cursor_key(b'B', mods, app_keys)),
        Key::ArrowRight => Some(encode_cursor_key(b'C', mods, app_keys)),
        Key::ArrowLeft => Some(encode_cursor_key(b'D', mods, app_keys)),
        Key::Home => Some(encode_cursor_key(b'H', mods, app_keys)),
        Key::End => Some(encode_cursor_key(b'F', mods, app_keys)),
        Key::Delete => Some(encode_tilde_key(3, mods)),
        Key::PageUp => Some(encode_tilde_key(5, mods)),
        Key::PageDown => Some(encode_tilde_key(6, mods)),
        Key::F(n) => {
            let seq = match n {
                1 => "\x1bOP",
                2 => "\x1bOQ",
                3 => "\x1bOR",
                4 => "\x1bOS",
                5 => "\x1b[15~",
                6 => "\x1b[17~",
                7 => "\x1b[18~",
                8 => "\x1b[19~",
                9 => "\x1b[20~",
                10 => "\x1b[21~",
                11 => "\x1b[23~",
                12 => "\x1b[24~",
                _ => return None,
            };
            Some(seq.as_bytes().to_vec())
        }
        Key::Character(ch) => {
            if mods.ctrl && !mods.alt {
                let lower = ch.to_ascii_lowercase();
                let ctrl_byte = match lower {
                    'a'..='z' => Some((lower as u8) - b'a' + 1),
                    '[' => Some(0x1B),
                    '\\' => Some(0x1C),
                    ']' => Some(0x1D),
                    '^' | '6' => Some(0x1E),
                    '_' | '/' => Some(0x1F),
                    '@' | '2' => Some(0x00),
                    _ => None,
                };
                if let Some(b) = ctrl_byte {
                    return Some(vec![b]);
                }
            }
            if mods.alt && !mods.ctrl {
                let mut out = vec![0x1B];
                if let Some(txt) = text
                    && !txt.is_empty()
                {
                    out.extend_from_slice(txt.as_bytes());
                } else {
                    let mut buf = [0_u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                return Some(out);
            }
            if let Some(txt) = text
                && !txt.is_empty()
            {
                return Some(txt.as_bytes().to_vec());
            }
            let mut buf = [0_u8; 4];
            Some(ch.encode_utf8(&mut buf).as_bytes().to_vec())
        }
        Key::Unknown(_) => text
            .filter(|t| !t.is_empty())
            .map(|t| t.as_bytes().to_vec()),
    }
}
