//! Authentic modal Vim editing engine for [`CodeEditorState`].
//!
//! Supports `Normal`, `Insert`, `Visual`, and `VisualLine` modes, numeric count prefixes (`5j`,
//! `3w`, `10G`, `2dd`), motions (`h/j/k/l`, `w/W/b/B/e/E`, `0/^/$`, `gg/G`, `f/F/t/T/;/,`, `%`,
//! `{`/`}`, `Ctrl+d/u`, `zz`), operators (`d`, `c`, `y`, `>`, `<`, `dd/cc/yy/>>/<</D/C/Y`),
//! text objects (`iw/aw`, `i"/a"`, `i'/a'`, `` i`/a` ``, `i(/a(/ib/ab`, `i{/a{/iB/aB`, `i[/a[`,
//! `i</a<`), linewise & charwise yank/paste register (`p`/`P`), `r<ch>`, `J`, `~`, `u`/`Ctrl+r`,
//! `:` Command Palette trigger, `/` Find trigger, `n`/`N` search jump, and `Ctrl+Arrow` /
//! `Ctrl+w h/j/k/l` pane focus navigation.

use std::cell::RefCell;
use std::ops::Range;

use iney_core::{KeyContext, KeyEvent};
use iney_platform::Key;
use iney_reactive::Signal;
use iney_text::CodeDocument;

use super::state::{CodeEditorConfig, CodeEditorState, line_height_for_font};

/// Active modal editing mode when Vim mode is enabled on a [`CodeEditorState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VimMode {
    #[default]
    Normal,
    Insert,
    Visual,
    VisualLine,
}

impl VimMode {
    /// Compact uppercase badge text rendered in the IDE status bar.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::Insert => "INSERT",
            Self::Visual => "VISUAL",
            Self::VisualLine => "V-LINE",
        }
    }
}

/// Cardinal pane/window focus direction requested by `Ctrl+Arrow` or `Ctrl+w h/j/k/l`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VimPaneDir {
    Left,
    Right,
    Up,
    Down,
}

/// Host IDE action emitted by Vim bindings that span beyond a single buffer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VimHostAction {
    /// Open the IDE Command Palette prefilled with `:` (Vim Ex command line).
    OpenCommandLine,
    /// Open the IDE Command Palette (`<Space>ff`).
    OpenPalette,
    /// Open the IDE Find bar (`/`).
    OpenSearch,
    /// Open Workspace Search sidebar (`<Space>fw`).
    OpenWorkspaceSearch,
    /// Jump to next (`true`) or previous (`false`) search match (`n` / `N`).
    SearchNext(bool),
    /// Switch focus to the neighboring IDE pane/window (`Ctrl+Arrow` in Normal mode / `Ctrl+w`).
    FocusDirection(VimPaneDir),
    /// Switch to the next open editor tab (`Tab` in Normal mode).
    NextTab,
    /// Switch to the previous open editor tab (`Shift+Tab` in Normal mode).
    PrevTab,
    /// Close the active buffer (`<Space>x` / `<Space>q`, prompting if unsaved).
    CloseBuffer,
    /// Save the active buffer (`<Space>w`).
    SaveBuffer,
    /// Focus the File Explorer sidebar (`<Space>e`).
    FocusExplorer,
    /// Open the Problems / Diagnostics bottom panel (`<Space>d`).
    ShowDiagnostics,
    /// Show LSP hover documentation popup at cursor (`K` / `Shift+K`).
    Hover,
    /// Jump to symbol definition via LSP (`gd`).
    GotoDefinition,
    /// Rename symbol under cursor via LSP (`<Space>rn`).
    RenameSymbol,
    /// Trigger LSP code actions / quick fixes (`<Space>ca`).
    CodeActions,
    /// Format active document via LSP (`<Space>fm`).
    FormatDocument,
    /// Jump to next diagnostic in active buffer (`]d`).
    NextDiagnostic,
    /// Jump to previous diagnostic in active buffer (`[d`).
    PrevDiagnostic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VimOperator {
    Delete,
    Change,
    Yank,
    Indent,
    Outdent,
}

impl VimOperator {
    const fn ch(self) -> char {
        match self {
            Self::Delete => 'd',
            Self::Change => 'c',
            Self::Yank => 'y',
            Self::Indent => '>',
            Self::Outdent => '<',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FindKind {
    ForwardOn,
    BackwardOn,
    ForwardTill,
    BackwardTill,
}

impl FindKind {
    const fn reversed(self) -> Self {
        match self {
            Self::ForwardOn => Self::BackwardOn,
            Self::BackwardOn => Self::ForwardOn,
            Self::ForwardTill => Self::BackwardTill,
            Self::BackwardTill => Self::ForwardTill,
        }
    }

    const fn ch(self) -> char {
        match self {
            Self::ForwardOn => 'f',
            Self::BackwardOn => 'F',
            Self::ForwardTill => 't',
            Self::BackwardTill => 'T',
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingPrefix {
    G,
    Z,
    BracketPrev, // `[` (e.g. `[d`)
    BracketNext, // `]` (e.g. `]d`)
    Leader,      // `<Space>`
    LeaderR,     // `<Space>r` (e.g. `<Space>rn` rename)
    LeaderC,     // `<Space>c` (e.g. `<Space>ca` code action)
    LeaderF,     // `<Space>f` (e.g. `<Space>ff`, `<Space>fw`, `<Space>fm`)
    Find(FindKind),
    ReplaceChar,
    TextObject(bool), // true = around (`a`), false = inner (`i`)
    WindowCmd,        // `Ctrl+w`
}

#[derive(Debug, Default)]
pub(super) struct VimEngineState {
    count: Option<usize>,
    operator: Option<VimOperator>,
    prefix: Option<PendingPrefix>,
    last_find: Option<(FindKind, char)>,
    visual_anchor: usize,
    visual_anchor_line: usize,
}

impl VimEngineState {
    pub(super) fn reset_pending(&mut self) {
        self.count = None;
        self.operator = None;
        self.prefix = None;
    }

    fn take_count(&mut self) -> (usize, bool) {
        match self.count.take() {
            Some(n) => (n.max(1), true),
            None => (1, false),
        }
    }

    fn pending_display(&self) -> String {
        let mut s = String::new();
        if let Some(c) = self.count {
            s.push_str(&c.to_string());
        }
        if let Some(op) = self.operator {
            s.push(op.ch());
        }
        if let Some(pref) = self.prefix {
            match pref {
                PendingPrefix::G => s.push('g'),
                PendingPrefix::Z => s.push('z'),
                PendingPrefix::BracketPrev => s.push('['),
                PendingPrefix::BracketNext => s.push(']'),
                PendingPrefix::Leader => s.push_str("<SPC>"),
                PendingPrefix::LeaderR => s.push_str("<SPC>r"),
                PendingPrefix::LeaderC => s.push_str("<SPC>c"),
                PendingPrefix::LeaderF => s.push_str("<SPC>f"),
                PendingPrefix::Find(k) => s.push(k.ch()),
                PendingPrefix::ReplaceChar => s.push('r'),
                PendingPrefix::TextObject(around) => s.push(if around { 'a' } else { 'i' }),
                PendingPrefix::WindowCmd => s.push_str("C-w"),
            }
        }
        s
    }
}

thread_local! {
    /// Process-local Vim yank/delete register `(text, is_linewise)` shared across all editor tabs.
    static VIM_REGISTER: RefCell<(String, bool)> = const { RefCell::new((String::new(), false)) };
}

fn store_register(text: String, linewise: bool, kctx: &mut KeyContext) {
    if !text.is_empty() {
        kctx.set_clipboard(text.clone());
    }
    VIM_REGISTER.with(|r| *r.borrow_mut() = (text, linewise));
}

fn load_register() -> (String, bool) {
    VIM_REGISTER.with(|r| r.borrow().clone())
}

fn event_char(ev: &KeyEvent<'_>) -> Option<char> {
    if let Some(t) = ev.text {
        let mut it = t.chars();
        if let Some(ch) = it.next()
            && it.next().is_none()
            && !ch.is_control()
        {
            return Some(ch);
        }
    }
    if let Key::Character(ch) = ev.key {
        if ev.modifiers.shift {
            if ch.is_ascii_lowercase() {
                return Some(ch.to_ascii_uppercase());
            }
            if let Some(up) = ch.to_uppercase().next()
                && up != ch
            {
                return Some(up);
            }
        }
        return Some(ch);
    }
    None
}

/// Maps non-Latin keyboard layout characters (Russian ЙЦУКЕН Cyrillic) to their physical QWERTY
/// Vim command equivalents so Normal/Visual/Leader commands work identically on any keyboard layout.
#[inline]
fn normalize_vim_char(ch: char) -> char {
    match ch {
        'й' => 'q',
        'ц' => 'w',
        'у' => 'e',
        'к' => 'r',
        'е' => 't',
        'н' => 'y',
        'г' => 'u',
        'ш' => 'i',
        'щ' => 'o',
        'з' => 'p',
        'х' => '[',
        'ъ' => ']',
        'ф' => 'a',
        'ы' => 's',
        'в' => 'd',
        'а' => 'f',
        'п' => 'g',
        'р' => 'h',
        'о' => 'j',
        'л' => 'k',
        'д' => 'l',
        'ж' => ';',
        'э' => '\'',
        'я' => 'z',
        'ч' => 'x',
        'с' => 'c',
        'м' => 'v',
        'и' => 'b',
        'т' => 'n',
        'ь' => 'm',
        'б' => ',',
        'ю' => '.',
        'ё' => '`',
        'Й' => 'Q',
        'Ц' => 'W',
        'У' => 'E',
        'К' => 'R',
        'Е' => 'T',
        'Н' => 'Y',
        'Г' => 'U',
        'Ш' => 'I',
        'Щ' => 'O',
        'З' => 'P',
        'Х' => '{',
        'Ъ' => '}',
        'Ф' => 'A',
        'Ы' => 'S',
        'В' => 'D',
        'А' => 'F',
        'П' => 'G',
        'Р' => 'H',
        'О' => 'J',
        'Л' => 'K',
        'Д' => 'L',
        'Ж' => ':',
        'Э' => '"',
        'Я' => 'Z',
        'Ч' => 'X',
        'С' => 'C',
        'М' => 'V',
        'И' => 'B',
        'Т' => 'N',
        'Ь' => 'M',
        'Б' => '<',
        'Ю' => '>',
        'Ё' => '~',
        other => other,
    }
}

#[inline]
fn event_vim_char(ev: &KeyEvent<'_>) -> Option<char> {
    event_char(ev).map(normalize_vim_char)
}

impl CodeEditorState {
    /// Returns whether Vim mode is currently active for `cfg` or this buffer.
    #[inline]
    #[must_use]
    pub fn is_vim_enabled(&self, cfg: CodeEditorConfig) -> bool {
        cfg.vim_mode_signal
            .map_or_else(|| self.vim_enabled.get_untracked(), Signal::get_untracked)
    }

    /// Switches Vim mode (`Normal` / `Insert` / `Visual` / `VisualLine`), clearing any pending
    /// operator sequence.
    pub fn set_vim_mode(&self, mode: VimMode) {
        self.vim_state.borrow_mut().reset_pending();
        self.vim_pending_keys.set(String::new());
        if self.vim_mode.get_untracked() != mode {
            self.vim_mode.set(mode);
        }
        self.cursor_version.update(|v| *v = v.wrapping_add(1));
    }

    /// Handles a key event under Vim modal semantics. Returns `Some(consumed)` if Vim handled or
    /// intentionally bubbled the event, or `None` to fall through to standard Insert editing.
    pub(super) fn handle_vim_key_event(
        &self,
        ev: &KeyEvent<'_>,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
    ) -> Option<bool> {
        let modifiers = ev.modifiers;
        let mode = self.vim_mode.get_untracked();

        // `Ctrl + Arrows` switch IDE windows/panes ONLY in Vim Normal mode!
        // In Insert mode `Ctrl+Left/Right` keep normal word navigation.
        if mode == VimMode::Normal && modifiers.ctrl && !modifiers.alt && !modifiers.shift {
            let dir = match ev.key {
                Key::ArrowLeft => Some(VimPaneDir::Left),
                Key::ArrowRight => Some(VimPaneDir::Right),
                Key::ArrowUp => Some(VimPaneDir::Up),
                Key::ArrowDown => Some(VimPaneDir::Down),
                _ => None,
            };
            if let Some(d) = dir {
                self.dismiss_completion();
                self.dismiss_hover();
                if self.emit_vim_action(VimHostAction::FocusDirection(d)) {
                    return Some(true);
                }
                return Some(false);
            }
        }

        if mode == VimMode::Insert {
            let is_esc = ev.key == Key::Escape
                || (modifiers.ctrl
                    && !modifiers.alt
                    && matches!(ev.key, Key::Character('[' | 'х' | 'Х')));
            if is_esc {
                self.dismiss_completion();
                self.dismiss_hover();
                self.clear_snippets();
                self.with_doc_mut(|doc| {
                    doc.break_undo_group();
                    let head = doc.primary_cursor().head;
                    let (line, col_b) = doc.byte_to_line_col(head);
                    if col_b > 0 {
                        let ls = doc.line_str(line).unwrap_or("");
                        let prev = prev_char_boundary(ls, col_b.min(ls.len()));
                        let new_pos = doc.line_col_to_byte(line, prev);
                        doc.set_cursor(new_pos);
                    }
                });
                self.set_vim_mode(VimMode::Normal);
                self.sync_cursor_only(false);
                return Some(true);
            }
            return None;
        }

        // Normal, Visual, and VisualLine modes.
        let handled = match mode {
            VimMode::Normal => self.handle_vim_normal(ev, kctx, cfg),
            VimMode::Visual | VimMode::VisualLine => self.handle_vim_visual(ev, kctx, cfg, mode),
            VimMode::Insert => unreachable!(),
        };
        let pending = self.vim_state.borrow().pending_display();
        if self.vim_pending_keys.with_untracked(|cur| cur != &pending) {
            self.vim_pending_keys.set(pending);
        }
        self.cursor_version.update(|v| *v = v.wrapping_add(1));
        Some(handled)
    }

    fn handle_vim_normal(
        &self,
        ev: &KeyEvent<'_>,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
    ) -> bool {
        let mods = ev.modifiers;
        let tab_w = cfg
            .tab_spaces_signal
            .map_or(cfg.tab_spaces, Signal::get_untracked)
            .clamp(1, 16);

        if ev.key == Key::Escape
            || (mods.ctrl && !mods.alt && matches!(ev.key, Key::Character('[' | 'х' | 'Х')))
        {
            self.dismiss_completion();
            self.dismiss_hover();
            self.clear_snippets();
            self.vim_state.borrow_mut().reset_pending();
            let had_multi = self.with_doc(|d| d.cursors().len() > 1);
            if had_multi {
                self.with_doc_mut(CodeDocument::clear_secondary_cursors);
                self.sync_cursor_only(false);
            }
            return true;
        }

        // Ctrl combinations in Normal mode (`Ctrl+w`, `Ctrl+r`, `Ctrl+d`, `Ctrl+u`).
        // Keep `Ctrl+S`, `Ctrl+P`, `Ctrl+F`, `Ctrl+B`, `Ctrl+J`, `Ctrl+O`, `Ctrl+,` etc. bubbling to IDE!
        if mods.ctrl && !mods.alt {
            let ctrl_ch = match ev.key {
                Key::Character(c) => Some(normalize_vim_char(c)),
                _ => None,
            };
            match ctrl_ch {
                Some('w' | 'W') if !mods.shift => {
                    self.vim_state.borrow_mut().prefix = Some(PendingPrefix::WindowCmd);
                    return true;
                }
                Some('r' | 'R') if !mods.shift && !cfg.read_only => {
                    let (count, _) = self.vim_state.borrow_mut().take_count();
                    self.vim_state.borrow_mut().reset_pending();
                    for _ in 0..count {
                        if !self.redo() {
                            break;
                        }
                    }
                    self.clamp_normal_cursor();
                    return true;
                }
                Some('d' | 'D') if !mods.shift => {
                    let (count, _) = self.vim_state.borrow_mut().take_count();
                    self.vim_state.borrow_mut().reset_pending();
                    self.vim_half_page(true, count, cfg);
                    return true;
                }
                Some('u' | 'U') if !mods.shift => {
                    let (count, _) = self.vim_state.borrow_mut().take_count();
                    self.vim_state.borrow_mut().reset_pending();
                    self.vim_half_page(false, count, cfg);
                    return true;
                }
                _ => return false,
            }
        }
        if mods.alt || mods.super_key {
            return false;
        }

        // Handle active prefix states first (`Ctrl+w`, `<Space>`, `r<ch>`, `f/F/t/T<ch>`, `g*`, `z*`, `[*`, `]*`, `i/a<obj>`).
        let active_prefix = self.vim_state.borrow().prefix;
        if let Some(pref) = active_prefix {
            match pref {
                PendingPrefix::WindowCmd => {
                    self.vim_state.borrow_mut().reset_pending();
                    let dir = match ev.key {
                        Key::ArrowLeft => Some(VimPaneDir::Left),
                        Key::ArrowRight => Some(VimPaneDir::Right),
                        Key::ArrowUp => Some(VimPaneDir::Up),
                        Key::ArrowDown => Some(VimPaneDir::Down),
                        _ => match event_vim_char(ev) {
                            Some('h' | 'H') => Some(VimPaneDir::Left),
                            Some('l' | 'L' | 'w' | 'W') => Some(VimPaneDir::Right),
                            Some('k' | 'K') => Some(VimPaneDir::Up),
                            Some('j' | 'J') => Some(VimPaneDir::Down),
                            _ => None,
                        },
                    };
                    if let Some(d) = dir {
                        let _ = self.emit_vim_action(VimHostAction::FocusDirection(d));
                    }
                    return true;
                }
                PendingPrefix::Leader => {
                    match event_vim_char(ev) {
                        Some('x' | 'q') => {
                            self.vim_state.borrow_mut().reset_pending();
                            let _ = self.emit_vim_action(VimHostAction::CloseBuffer);
                        }
                        Some('w') => {
                            self.vim_state.borrow_mut().reset_pending();
                            let _ = self.emit_vim_action(VimHostAction::SaveBuffer);
                        }
                        Some('e') => {
                            self.vim_state.borrow_mut().reset_pending();
                            let _ = self.emit_vim_action(VimHostAction::FocusExplorer);
                        }
                        Some('d') => {
                            self.vim_state.borrow_mut().reset_pending();
                            let _ = self.emit_vim_action(VimHostAction::ShowDiagnostics);
                        }
                        Some('r') => {
                            self.vim_state.borrow_mut().prefix = Some(PendingPrefix::LeaderR);
                        }
                        Some('c') => {
                            self.vim_state.borrow_mut().prefix = Some(PendingPrefix::LeaderC);
                        }
                        Some('f') => {
                            self.vim_state.borrow_mut().prefix = Some(PendingPrefix::LeaderF);
                        }
                        _ => {
                            self.vim_state.borrow_mut().reset_pending();
                        }
                    }
                    return true;
                }
                PendingPrefix::LeaderR => {
                    self.vim_state.borrow_mut().reset_pending();
                    if matches!(event_vim_char(ev), Some('n' | 'a')) {
                        let _ = self.emit_vim_action(VimHostAction::RenameSymbol);
                    }
                    return true;
                }
                PendingPrefix::LeaderC => {
                    self.vim_state.borrow_mut().reset_pending();
                    if matches!(event_vim_char(ev), Some('a')) {
                        let _ = self.emit_vim_action(VimHostAction::CodeActions);
                    }
                    return true;
                }
                PendingPrefix::LeaderF => {
                    self.vim_state.borrow_mut().reset_pending();
                    match event_vim_char(ev) {
                        Some('f') => {
                            let _ = self.emit_vim_action(VimHostAction::OpenPalette);
                        }
                        Some('w') => {
                            let _ = self.emit_vim_action(VimHostAction::OpenWorkspaceSearch);
                        }
                        Some('m') => {
                            let _ = self.emit_vim_action(VimHostAction::FormatDocument);
                        }
                        _ => {}
                    }
                    return true;
                }
                PendingPrefix::BracketPrev => {
                    self.vim_state.borrow_mut().reset_pending();
                    if matches!(event_vim_char(ev), Some('d')) {
                        let _ = self.emit_vim_action(VimHostAction::PrevDiagnostic);
                    }
                    return true;
                }
                PendingPrefix::BracketNext => {
                    self.vim_state.borrow_mut().reset_pending();
                    if matches!(event_vim_char(ev), Some('d')) {
                        let _ = self.emit_vim_action(VimHostAction::NextDiagnostic);
                    }
                    return true;
                }
                PendingPrefix::ReplaceChar => {
                    let (count, _) = self.vim_state.borrow_mut().take_count();
                    self.vim_state.borrow_mut().reset_pending();
                    if !cfg.read_only
                        && let Some(ch) = event_char(ev)
                    {
                        self.vim_replace_chars(ch, count);
                    }
                    return true;
                }
                PendingPrefix::Find(kind) => {
                    if let Some(ch) = event_char(ev) {
                        let (count, op) = {
                            let mut vs = self.vim_state.borrow_mut();
                            vs.prefix = None;
                            vs.last_find = Some((kind, ch));
                            let (c, _) = vs.take_count();
                            let o = vs.operator.take();
                            (c, o)
                        };
                        self.apply_vim_motion(
                            |doc, pos| find_char_motion(doc, pos, kind, ch, count),
                            op,
                            kctx,
                            cfg,
                            tab_w,
                        );
                    } else {
                        self.vim_state.borrow_mut().reset_pending();
                    }
                    return true;
                }
                PendingPrefix::G => {
                    self.vim_state.borrow_mut().prefix = None;
                    match event_vim_char(ev) {
                        Some('g') => {
                            let (count, has_count, op) = {
                                let mut vs = self.vim_state.borrow_mut();
                                let (c, hc) = vs.take_count();
                                let o = vs.operator.take();
                                (c, hc, o)
                            };
                            let target_line = if has_count {
                                count.saturating_sub(1)
                            } else {
                                0
                            };
                            self.apply_vim_motion(
                                |doc, _| Some((first_non_ws_byte(doc, target_line), true, true)),
                                op,
                                kctx,
                                cfg,
                                tab_w,
                            );
                        }
                        Some('d') => {
                            self.vim_state.borrow_mut().reset_pending();
                            let _ = self.emit_vim_action(VimHostAction::GotoDefinition);
                        }
                        _ => {
                            self.vim_state.borrow_mut().reset_pending();
                        }
                    }
                    return true;
                }
                PendingPrefix::Z => {
                    self.vim_state.borrow_mut().reset_pending();
                    if let Some('z') = event_vim_char(ev) {
                        let line = self.with_doc(|d| d.primary_line_col().0);
                        let lh =
                            line_height_for_font(cfg.font_size_signal.map_or_else(
                                || self.font_size.get_untracked(),
                                Signal::get_untracked,
                            ));
                        let vh = self.viewport_height.get_untracked().max(lh);
                        let target_y = ((line as f32) * lh - (vh * 0.5) + (lh * 0.5)).max(0.0);
                        self.scroll_to_offset.set(Some(target_y));
                    }
                    return true;
                }
                PendingPrefix::TextObject(around) => {
                    let op = {
                        let mut vs = self.vim_state.borrow_mut();
                        vs.prefix = None;
                        let _ = vs.take_count();
                        vs.operator.take()
                    };
                    if let Some(op) = op
                        && let Some(ch) = event_vim_char(ev)
                    {
                        let range = self.with_doc(|doc| {
                            let pos = doc.primary_cursor().head;
                            resolve_text_object(doc, pos, ch, around)
                        });
                        if let Some(r) = range {
                            self.execute_operator_range(op, r, false, kctx, cfg, tab_w);
                        }
                    }
                    return true;
                }
            }
        }

        // Special keys in Normal mode (`Tab`/`Shift+Tab` switch tabs, `Space` is Leader key!).
        match ev.key {
            Key::Tab => {
                self.vim_state.borrow_mut().reset_pending();
                let act = if mods.shift {
                    VimHostAction::PrevTab
                } else {
                    VimHostAction::NextTab
                };
                let _ = self.emit_vim_action(act);
                return true;
            }
            Key::Space => {
                if self.vim_state.borrow().operator.is_none() {
                    self.vim_state.borrow_mut().prefix = Some(PendingPrefix::Leader);
                    return true;
                }
                return self.normal_motion_char('l', kctx, cfg, tab_w);
            }
            Key::ArrowLeft | Key::Backspace => {
                return self.normal_motion_char('h', kctx, cfg, tab_w);
            }
            Key::ArrowRight => return self.normal_motion_char('l', kctx, cfg, tab_w),
            Key::ArrowUp => return self.normal_motion_char('k', kctx, cfg, tab_w),
            Key::ArrowDown | Key::Enter => return self.normal_motion_char('j', kctx, cfg, tab_w),
            Key::Home => return self.normal_motion_char('0', kctx, cfg, tab_w),
            Key::End => return self.normal_motion_char('$', kctx, cfg, tab_w),
            Key::PageUp => {
                let (count, _) = self.vim_state.borrow_mut().take_count();
                self.vim_state.borrow_mut().reset_pending();
                self.vim_half_page(false, count * 2, cfg);
                return true;
            }
            Key::PageDown => {
                let (count, _) = self.vim_state.borrow_mut().take_count();
                self.vim_state.borrow_mut().reset_pending();
                self.vim_half_page(true, count * 2, cfg);
                return true;
            }
            _ => {}
        }

        let Some(ch) = event_vim_char(ev) else {
            return false;
        };

        // Numeric count prefix (`1..=9`, or `0` once count already started).
        if ch.is_ascii_digit() {
            let digit = (ch as u8 - b'0') as usize;
            let mut vs = self.vim_state.borrow_mut();
            if digit > 0 || vs.count.is_some() {
                let next = vs
                    .count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit)
                    .min(9999);
                vs.count = Some(next);
                return true;
            }
        }

        let pending_op = self.vim_state.borrow().operator;

        // If an operator is pending (`d`, `c`, `y`, `>`, `<`), check linewise doubles or text objects.
        if let Some(op) = pending_op {
            if ch == op.ch() {
                let (count, _) = {
                    let mut vs = self.vim_state.borrow_mut();
                    vs.operator = None;
                    vs.take_count()
                };
                let (start_line, end_line) = self.with_doc(|doc| {
                    let cur = doc.primary_line_col().0;
                    let last =
                        (cur + count.saturating_sub(1)).min(doc.line_count().saturating_sub(1));
                    (cur, last)
                });
                self.execute_operator_lines(op, start_line, end_line, kctx, cfg, tab_w);
                return true;
            }
            if matches!(
                op,
                VimOperator::Delete | VimOperator::Change | VimOperator::Yank
            ) && matches!(ch, 'i' | 'a')
            {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::TextObject(ch == 'a'));
                return true;
            }
        }

        // Prefix starters (`g`, `z`, `[`, `]`, `f/F/t/T`, `r`).
        match ch {
            'g' => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::G);
                return true;
            }
            'z' if pending_op.is_none() => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::Z);
                return true;
            }
            '[' if pending_op.is_none() => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::BracketPrev);
                return true;
            }
            ']' if pending_op.is_none() => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::BracketNext);
                return true;
            }
            'f' => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::Find(FindKind::ForwardOn));
                return true;
            }
            'F' => {
                self.vim_state.borrow_mut().prefix =
                    Some(PendingPrefix::Find(FindKind::BackwardOn));
                return true;
            }
            't' => {
                self.vim_state.borrow_mut().prefix =
                    Some(PendingPrefix::Find(FindKind::ForwardTill));
                return true;
            }
            'T' => {
                self.vim_state.borrow_mut().prefix =
                    Some(PendingPrefix::Find(FindKind::BackwardTill));
                return true;
            }
            'r' if pending_op.is_none() => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::ReplaceChar);
                return true;
            }
            _ => {}
        }

        // Motions (also complete any pending operator!).
        if matches!(
            ch,
            'h' | 'j'
                | 'k'
                | 'l'
                | 'w'
                | 'W'
                | 'b'
                | 'B'
                | 'e'
                | 'E'
                | '0'
                | '^'
                | '$'
                | 'G'
                | ';'
                | ','
                | '%'
                | '{'
                | '}'
        ) {
            return self.normal_motion_char(ch, kctx, cfg, tab_w);
        }

        // Operators (only when no operator already pending).
        if pending_op.is_none() {
            match ch {
                'd' => {
                    self.vim_state.borrow_mut().operator = Some(VimOperator::Delete);
                    return true;
                }
                'c' => {
                    self.vim_state.borrow_mut().operator = Some(VimOperator::Change);
                    return true;
                }
                'y' => {
                    self.vim_state.borrow_mut().operator = Some(VimOperator::Yank);
                    return true;
                }
                '>' => {
                    self.vim_state.borrow_mut().operator = Some(VimOperator::Indent);
                    return true;
                }
                '<' => {
                    self.vim_state.borrow_mut().operator = Some(VimOperator::Outdent);
                    return true;
                }
                _ => {}
            }
        } else {
            // Unrecognized motion cancels pending operator cleanly.
            self.vim_state.borrow_mut().reset_pending();
            return true;
        }

        // Host commands, mode transitions, and standalone edits in Normal mode.
        let (count, _) = self.vim_state.borrow_mut().take_count();
        self.vim_state.borrow_mut().reset_pending();

        match ch {
            ':' => {
                let _ = self.emit_vim_action(VimHostAction::OpenCommandLine);
            }
            'K' => {
                let _ = self.emit_vim_action(VimHostAction::Hover);
            }
            '/' => {
                let _ = self.emit_vim_action(VimHostAction::OpenSearch);
            }
            'n' => {
                let _ = self.emit_vim_action(VimHostAction::SearchNext(true));
            }
            'N' => {
                let _ = self.emit_vim_action(VimHostAction::SearchNext(false));
            }
            'i' if !cfg.read_only => {
                self.with_doc_mut(CodeDocument::break_undo_group);
                self.set_vim_mode(VimMode::Insert);
            }
            'I' if !cfg.read_only => {
                self.with_doc_mut(|doc| {
                    doc.break_undo_group();
                    let line = doc.primary_line_col().0;
                    doc.set_cursor(first_non_ws_byte(doc, line));
                });
                self.sync_cursor_only(true);
                self.set_vim_mode(VimMode::Insert);
            }
            'a' if !cfg.read_only => {
                self.with_doc_mut(|doc| {
                    doc.break_undo_group();
                    let head = doc.primary_cursor().head;
                    let (line, col_b) = doc.byte_to_line_col(head);
                    let ls = doc.line_str(line).unwrap_or("");
                    if col_b < ls.len() {
                        let next = next_char_boundary(ls, col_b);
                        doc.set_cursor(doc.line_col_to_byte(line, next));
                    }
                });
                self.sync_cursor_only(true);
                self.set_vim_mode(VimMode::Insert);
            }
            'A' if !cfg.read_only => {
                self.with_doc_mut(|doc| {
                    doc.break_undo_group();
                    let line = doc.primary_line_col().0;
                    let end = doc.line_range(line).map_or(doc.text().len(), |r| r.end);
                    doc.set_cursor(end);
                });
                self.sync_cursor_only(true);
                self.set_vim_mode(VimMode::Insert);
            }
            'o' if !cfg.read_only => {
                self.with_doc_mut(|doc| {
                    doc.break_undo_group();
                    let line = doc.primary_line_col().0;
                    let end = doc.line_range(line).map_or(doc.text().len(), |r| r.end);
                    doc.set_cursor(end);
                    doc.insert_newline_auto_indent();
                });
                self.after_content_mutation(true);
                self.set_vim_mode(VimMode::Insert);
            }
            'O' if !cfg.read_only => {
                self.with_doc_mut(|doc| {
                    doc.break_undo_group();
                    let line = doc.primary_line_col().0;
                    let indent: String = doc
                        .line_str(line)
                        .unwrap_or("")
                        .chars()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .collect();
                    let line_start = doc.line_col_to_byte(line, 0);
                    let insert = format!("{indent}\n");
                    doc.replace_range(line_start..line_start, &insert);
                    doc.set_cursor(line_start + indent.len());
                });
                self.after_content_mutation(true);
                self.set_vim_mode(VimMode::Insert);
            }
            's' if !cfg.read_only => {
                self.vim_delete_chars_under(count, kctx);
                self.set_vim_mode(VimMode::Insert);
            }
            'S' if !cfg.read_only => {
                let (start_line, end_line) = self.with_doc(|doc| {
                    let cur = doc.primary_line_col().0;
                    let last =
                        (cur + count.saturating_sub(1)).min(doc.line_count().saturating_sub(1));
                    (cur, last)
                });
                self.execute_operator_lines(
                    VimOperator::Change,
                    start_line,
                    end_line,
                    kctx,
                    cfg,
                    tab_w,
                );
            }
            'v' => {
                let (head, end_pos, line) = self.with_doc(|doc| {
                    let h = doc.primary_cursor().head;
                    let (ln, cb) = doc.byte_to_line_col(h);
                    let ls = doc.line_str(ln).unwrap_or("");
                    let next = if cb < ls.len() {
                        doc.line_col_to_byte(ln, next_char_boundary(ls, cb))
                    } else {
                        h
                    };
                    (h, next, ln)
                });
                {
                    let mut vs = self.vim_state.borrow_mut();
                    vs.visual_anchor = head;
                    vs.visual_anchor_line = line;
                }
                self.with_doc_mut(|doc| doc.set_selection(head, end_pos));
                self.sync_cursor_only(false);
                self.set_vim_mode(VimMode::Visual);
            }
            'V' => {
                let line = self.with_doc(|doc| doc.primary_line_col().0);
                {
                    let mut vs = self.vim_state.borrow_mut();
                    vs.visual_anchor_line = line;
                    vs.visual_anchor = self.with_doc(|d| d.line_col_to_byte(line, 0));
                }
                self.select_visual_lines(line, line);
                self.set_vim_mode(VimMode::VisualLine);
            }
            'x' if !cfg.read_only => {
                self.vim_delete_chars_under(count, kctx);
                self.clamp_normal_cursor();
            }
            'X' if !cfg.read_only => {
                self.vim_delete_chars_before(count, kctx);
            }
            'D' if !cfg.read_only => {
                let range = self.with_doc(|doc| {
                    let head = doc.primary_cursor().head;
                    let line = doc.byte_to_line_col(head).0;
                    let end = doc.line_range(line).map_or(head, |r| r.end);
                    head..end
                });
                self.execute_operator_range(VimOperator::Delete, range, false, kctx, cfg, tab_w);
            }
            'C' if !cfg.read_only => {
                let range = self.with_doc(|doc| {
                    let head = doc.primary_cursor().head;
                    let line = doc.byte_to_line_col(head).0;
                    let end = doc.line_range(line).map_or(head, |r| r.end);
                    head..end
                });
                self.execute_operator_range(VimOperator::Change, range, false, kctx, cfg, tab_w);
            }
            'Y' => {
                let (start_line, end_line) = self.with_doc(|doc| {
                    let cur = doc.primary_line_col().0;
                    let last =
                        (cur + count.saturating_sub(1)).min(doc.line_count().saturating_sub(1));
                    (cur, last)
                });
                self.execute_operator_lines(
                    VimOperator::Yank,
                    start_line,
                    end_line,
                    kctx,
                    cfg,
                    tab_w,
                );
            }
            'p' if !cfg.read_only => {
                self.vim_paste(true, count);
            }
            'P' if !cfg.read_only => {
                self.vim_paste(false, count);
            }
            'u' if !cfg.read_only => {
                for _ in 0..count {
                    if !self.undo() {
                        break;
                    }
                }
                self.clamp_normal_cursor();
            }
            'J' if !cfg.read_only => {
                self.vim_join_lines(count);
            }
            '~' if !cfg.read_only => {
                self.vim_toggle_case_under(count);
            }
            _ => {}
        }
        true
    }

    fn handle_vim_visual(
        &self,
        ev: &KeyEvent<'_>,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
        mode: VimMode,
    ) -> bool {
        let modifiers = ev.modifiers;
        let tab_w = cfg
            .tab_spaces_signal
            .map_or(cfg.tab_spaces, Signal::get_untracked)
            .clamp(1, 16);

        if ev.key == Key::Escape
            || (modifiers.ctrl
                && !modifiers.alt
                && matches!(ev.key, Key::Character('[' | 'х' | 'Х')))
        {
            self.exit_visual_to_normal();
            return true;
        }

        if modifiers.ctrl && !modifiers.alt {
            let ctrl_ch = match ev.key {
                Key::Character(c) => Some(normalize_vim_char(c)),
                _ => None,
            };
            match ctrl_ch {
                Some('d' | 'D') if !modifiers.shift => {
                    let (count, _) = self.vim_state.borrow_mut().take_count();
                    self.vim_state.borrow_mut().reset_pending();
                    self.visual_move_half_page(true, count, cfg, mode);
                    return true;
                }
                Some('u' | 'U') if !modifiers.shift => {
                    let (count, _) = self.vim_state.borrow_mut().take_count();
                    self.vim_state.borrow_mut().reset_pending();
                    self.visual_move_half_page(false, count, cfg, mode);
                    return true;
                }
                _ => return false,
            }
        }
        if modifiers.alt || modifiers.super_key {
            return false;
        }

        // Prefix handling inside Visual (`g`, `f/F/t/T`, `i/a<obj>`).
        let active_prefix = self.vim_state.borrow().prefix;
        if let Some(pref) = active_prefix {
            match pref {
                PendingPrefix::G => {
                    self.vim_state.borrow_mut().prefix = None;
                    if let Some('g') = event_vim_char(ev) {
                        let (count, has_count) = self.vim_state.borrow_mut().take_count();
                        let line = if has_count {
                            count.saturating_sub(1)
                        } else {
                            0
                        };
                        let target = self.with_doc(|d| first_non_ws_byte(d, line));
                        self.update_visual_head(target, mode);
                    } else {
                        self.vim_state.borrow_mut().reset_pending();
                    }
                    return true;
                }
                PendingPrefix::Find(kind) => {
                    if let Some(ch) = event_char(ev) {
                        let count = {
                            let mut vs = self.vim_state.borrow_mut();
                            vs.prefix = None;
                            vs.last_find = Some((kind, ch));
                            vs.take_count().0
                        };
                        let cur_pos = self.visual_head_char_pos(mode);
                        if let Some((target, _, _)) =
                            self.with_doc(|d| find_char_motion(d, cur_pos, kind, ch, count))
                        {
                            self.update_visual_head(target, mode);
                        }
                    } else {
                        self.vim_state.borrow_mut().reset_pending();
                    }
                    return true;
                }
                PendingPrefix::TextObject(around) => {
                    self.vim_state.borrow_mut().reset_pending();
                    if let Some(ch) = event_vim_char(ev) {
                        let pos = self.visual_head_char_pos(mode);
                        if let Some(r) =
                            self.with_doc(|doc| resolve_text_object(doc, pos, ch, around))
                        {
                            self.vim_state.borrow_mut().visual_anchor = r.start;
                            self.with_doc_mut(|doc| doc.set_selection(r.start, r.end));
                            self.sync_cursor_only(true);
                            self.set_vim_mode(VimMode::Visual);
                        }
                    }
                    return true;
                }
                _ => {
                    self.vim_state.borrow_mut().reset_pending();
                }
            }
        }

        // Arrow keys extend visual selection.
        match ev.key {
            Key::ArrowLeft => return self.visual_motion_char('h', mode),
            Key::ArrowRight => return self.visual_motion_char('l', mode),
            Key::ArrowUp => return self.visual_motion_char('k', mode),
            Key::ArrowDown => return self.visual_motion_char('j', mode),
            Key::Home => return self.visual_motion_char('0', mode),
            Key::End => return self.visual_motion_char('$', mode),
            _ => {}
        }

        let Some(ch) = event_vim_char(ev) else {
            return false;
        };

        if ch.is_ascii_digit() {
            let digit = (ch as u8 - b'0') as usize;
            let mut vs = self.vim_state.borrow_mut();
            if digit > 0 || vs.count.is_some() {
                let next = vs
                    .count
                    .unwrap_or(0)
                    .saturating_mul(10)
                    .saturating_add(digit)
                    .min(9999);
                vs.count = Some(next);
                return true;
            }
        }

        match ch {
            'g' => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::G);
                return true;
            }
            'f' => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::Find(FindKind::ForwardOn));
                return true;
            }
            'F' => {
                self.vim_state.borrow_mut().prefix =
                    Some(PendingPrefix::Find(FindKind::BackwardOn));
                return true;
            }
            't' => {
                self.vim_state.borrow_mut().prefix =
                    Some(PendingPrefix::Find(FindKind::ForwardTill));
                return true;
            }
            'T' => {
                self.vim_state.borrow_mut().prefix =
                    Some(PendingPrefix::Find(FindKind::BackwardTill));
                return true;
            }
            'i' | 'a' => {
                self.vim_state.borrow_mut().prefix = Some(PendingPrefix::TextObject(ch == 'a'));
                return true;
            }
            'h' | 'j' | 'k' | 'l' | 'w' | 'W' | 'b' | 'B' | 'e' | 'E' | '0' | '^' | '$' | 'G'
            | ';' | ',' | '%' | '{' | '}' => {
                return self.visual_motion_char(ch, mode);
            }
            _ => {}
        }

        self.vim_state.borrow_mut().reset_pending();

        match ch {
            'v' => {
                if mode == VimMode::Visual {
                    self.exit_visual_to_normal();
                } else {
                    self.set_vim_mode(VimMode::Visual);
                }
            }
            'V' => {
                if mode == VimMode::VisualLine {
                    self.exit_visual_to_normal();
                } else {
                    let (a_ln, h_ln) = self.with_doc(|doc| {
                        let c = doc.primary_cursor();
                        (
                            doc.byte_to_line_col(c.anchor).0,
                            doc.byte_to_line_col(c.head).0,
                        )
                    });
                    self.vim_state.borrow_mut().visual_anchor_line = a_ln;
                    self.select_visual_lines(a_ln, h_ln);
                    self.set_vim_mode(VimMode::VisualLine);
                }
            }
            'o' => {
                self.with_doc_mut(|doc| {
                    let c = doc.primary_cursor();
                    doc.set_selection(c.head, c.anchor);
                });
                let new_anchor = self.with_doc(|d| d.primary_cursor().anchor);
                let new_anchor_line = self.with_doc(|d| d.byte_to_line_col(new_anchor).0);
                {
                    let mut vs = self.vim_state.borrow_mut();
                    vs.visual_anchor = new_anchor;
                    vs.visual_anchor_line = new_anchor_line;
                }
                self.sync_cursor_only(true);
            }
            ':' => {
                self.exit_visual_to_normal();
                let _ = self.emit_vim_action(VimHostAction::OpenCommandLine);
            }
            'd' | 'x' if !cfg.read_only => {
                let (range, linewise) = self.visual_selection_range(mode);
                self.set_vim_mode(VimMode::Normal);
                self.execute_operator_range(VimOperator::Delete, range, linewise, kctx, cfg, tab_w);
            }
            'c' | 's' if !cfg.read_only => {
                let (range, linewise) = self.visual_selection_range(mode);
                if linewise {
                    let (lo, hi) = self.with_doc(|doc| {
                        let s = doc.byte_to_line_col(range.start).0;
                        let e_byte = range.end.saturating_sub(1).max(range.start);
                        let e = doc.byte_to_line_col(e_byte).0;
                        (s, e)
                    });
                    self.set_vim_mode(VimMode::Normal);
                    self.execute_operator_lines(VimOperator::Change, lo, hi, kctx, cfg, tab_w);
                } else {
                    self.set_vim_mode(VimMode::Normal);
                    self.execute_operator_range(
                        VimOperator::Change,
                        range,
                        false,
                        kctx,
                        cfg,
                        tab_w,
                    );
                }
            }
            'y' => {
                let (range, linewise) = self.visual_selection_range(mode);
                self.set_vim_mode(VimMode::Normal);
                self.execute_operator_range(VimOperator::Yank, range, linewise, kctx, cfg, tab_w);
            }
            'p' if !cfg.read_only => {
                let (range, _) = self.visual_selection_range(mode);
                let (reg_text, _) = load_register();
                if !reg_text.is_empty() {
                    let deleted = self.with_doc(|d| d.text()[range.clone()].to_owned());
                    self.replace_byte_range(range, &reg_text);
                    store_register(deleted, mode == VimMode::VisualLine, kctx);
                }
                self.set_vim_mode(VimMode::Normal);
                self.clamp_normal_cursor();
            }
            '>' if !cfg.read_only => {
                self.indent(tab_w);
                self.exit_visual_to_normal();
            }
            '<' if !cfg.read_only => {
                self.outdent(tab_w);
                self.exit_visual_to_normal();
            }
            'u' if !cfg.read_only => {
                let _ = self.transform_selection(str::to_lowercase);
                self.exit_visual_to_normal();
            }
            'U' if !cfg.read_only => {
                let _ = self.transform_selection(str::to_uppercase);
                self.exit_visual_to_normal();
            }
            '~' if !cfg.read_only => {
                let _ = self.transform_selection(toggle_case_str);
                self.exit_visual_to_normal();
            }
            _ => {}
        }
        true
    }

    fn normal_motion_char(
        &self,
        ch: char,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
        tab_w: usize,
    ) -> bool {
        let (count, has_count, op, last_find) = {
            let mut vs = self.vim_state.borrow_mut();
            let (c, hc) = vs.take_count();
            let o = vs.operator.take();
            let lf = vs.last_find;
            (c, hc, o, lf)
        };
        let is_change = op == Some(VimOperator::Change);
        self.apply_vim_motion(
            |doc, pos| resolve_motion_char(doc, pos, ch, count, has_count, last_find, is_change),
            op,
            kctx,
            cfg,
            tab_w,
        );
        true
    }

    fn visual_motion_char(&self, ch: char, mode: VimMode) -> bool {
        let (count, has_count, last_find) = {
            let mut vs = self.vim_state.borrow_mut();
            let (c, hc) = vs.take_count();
            let lf = vs.last_find;
            (c, hc, lf)
        };
        let cur_pos = self.visual_head_char_pos(mode);
        if let Some((target, _, _)) = self.with_doc(|doc| {
            resolve_motion_char(doc, cur_pos, ch, count, has_count, last_find, false)
        }) {
            self.update_visual_head(target, mode);
        }
        true
    }

    fn apply_vim_motion(
        &self,
        motion: impl FnOnce(&CodeDocument, usize) -> Option<(usize, bool, bool)>,
        op: Option<VimOperator>,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
        tab_w: usize,
    ) {
        let start = self.with_doc(|d| d.primary_cursor().head);
        let Some((target, inclusive, linewise)) = self.with_doc(|d| motion(d, start)) else {
            return;
        };

        let Some(op) = op else {
            self.with_doc_mut(|doc| doc.set_cursor(target));
            self.sync_cursor_only(true);
            return;
        };

        if linewise {
            let (lo_line, hi_line) = self.with_doc(|doc| {
                let a = doc.byte_to_line_col(start).0;
                let b = doc.byte_to_line_col(target).0;
                (a.min(b), a.max(b))
            });
            self.execute_operator_lines(op, lo_line, hi_line, kctx, cfg, tab_w);
            return;
        }

        let (lo, hi) = if target >= start {
            let end = if inclusive {
                self.with_doc(|doc| next_char_on_line_or_eof(doc, target))
            } else {
                target
            };
            (start, end)
        } else {
            let end = if inclusive {
                self.with_doc(|doc| next_char_on_line_or_eof(doc, start))
            } else {
                start
            };
            (target, end)
        };

        if lo < hi {
            self.execute_operator_range(op, lo..hi, false, kctx, cfg, tab_w);
        }
    }

    fn execute_operator_range(
        &self,
        op: VimOperator,
        range: Range<usize>,
        linewise: bool,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
        tab_w: usize,
    ) {
        if range.start >= range.end {
            if op == VimOperator::Change && !cfg.read_only {
                self.set_vim_mode(VimMode::Insert);
            }
            return;
        }
        match op {
            VimOperator::Yank => {
                let yanked = self.with_doc(|d| d.text()[range.clone()].to_owned());
                store_register(yanked, linewise, kctx);
                self.with_doc_mut(|d| d.set_cursor(range.start));
                self.sync_cursor_only(false);
            }
            VimOperator::Delete if !cfg.read_only => {
                let deleted = self.with_doc(|d| d.text()[range.clone()].to_owned());
                store_register(deleted, linewise, kctx);
                self.replace_byte_range(range, "");
                self.clamp_normal_cursor();
            }
            VimOperator::Change if !cfg.read_only => {
                let deleted = self.with_doc(|d| d.text()[range.clone()].to_owned());
                store_register(deleted, linewise, kctx);
                self.replace_byte_range(range, "");
                self.set_vim_mode(VimMode::Insert);
            }
            VimOperator::Indent if !cfg.read_only => {
                self.with_doc_mut(|d| d.set_selection(range.start, range.end));
                self.indent(tab_w);
                self.with_doc_mut(|d| d.set_cursor(range.start));
                self.sync_cursor_only(false);
            }
            VimOperator::Outdent if !cfg.read_only => {
                self.with_doc_mut(|d| d.set_selection(range.start, range.end));
                self.outdent(tab_w);
                self.with_doc_mut(|d| d.set_cursor(range.start));
                self.sync_cursor_only(false);
            }
            _ => {}
        }
    }

    fn execute_operator_lines(
        &self,
        op: VimOperator,
        start_line: usize,
        end_line: usize,
        kctx: &mut KeyContext,
        cfg: CodeEditorConfig,
        tab_w: usize,
    ) {
        let (lo, hi) = (start_line.min(end_line), start_line.max(end_line));
        match op {
            VimOperator::Yank => {
                let yanked = self.with_doc(|doc| {
                    let s = doc.line_col_to_byte(lo, 0);
                    let e = doc.line_range(hi).map_or(doc.text().len(), |r| r.end);
                    doc.text()[s..e].to_owned()
                });
                store_register(yanked, true, kctx);
            }
            VimOperator::Delete if !cfg.read_only => {
                let (del_range, yanked) = self.with_doc(|doc| {
                    let line_count = doc.line_count();
                    let content_start = doc.line_col_to_byte(lo, 0);
                    let content_end = doc.line_range(hi).map_or(doc.text().len(), |r| r.end);
                    let yanked = doc.text()[content_start..content_end].to_owned();
                    let full_end = doc.line_full_range(hi).map_or(doc.text().len(), |r| r.end);
                    // Deleting the last line(s) also removes the preceding newline so no trailing blank line stays.
                    let del_start = if hi + 1 >= line_count && lo > 0 {
                        doc.line_range(lo - 1).map_or(content_start, |r| r.end)
                    } else {
                        content_start
                    };
                    (del_start..full_end, yanked)
                });
                store_register(yanked, true, kctx);
                self.replace_byte_range(del_range, "");
                let target_line = lo.min(self.with_doc(|d| d.line_count().saturating_sub(1)));
                let target_pos = self.with_doc(|d| first_non_ws_byte(d, target_line));
                self.with_doc_mut(|d| d.set_cursor(target_pos));
                self.sync_cursor_only(true);
            }
            VimOperator::Change if !cfg.read_only => {
                let (replace_range, indent, yanked) = self.with_doc(|doc| {
                    let s = doc.line_col_to_byte(lo, 0);
                    let e = doc.line_range(hi).map_or(doc.text().len(), |r| r.end);
                    let indent: String = doc
                        .line_str(lo)
                        .unwrap_or("")
                        .chars()
                        .take_while(|c| *c == ' ' || *c == '\t')
                        .collect();
                    (s..e, indent, doc.text()[s..e].to_owned())
                });
                store_register(yanked, true, kctx);
                self.replace_byte_range(replace_range, &indent);
                self.set_vim_mode(VimMode::Insert);
            }
            VimOperator::Indent if !cfg.read_only => {
                let (s, e) = self.with_doc(|doc| {
                    let s = doc.line_col_to_byte(lo, 0);
                    let e = doc.line_range(hi).map_or(doc.text().len(), |r| r.end);
                    (s, e)
                });
                self.with_doc_mut(|d| d.set_selection(s, e.max(s)));
                self.indent(tab_w);
                let pos = self.with_doc(|d| first_non_ws_byte(d, lo));
                self.with_doc_mut(|d| d.set_cursor(pos));
                self.sync_cursor_only(false);
            }
            VimOperator::Outdent if !cfg.read_only => {
                let (s, e) = self.with_doc(|doc| {
                    let s = doc.line_col_to_byte(lo, 0);
                    let e = doc.line_range(hi).map_or(doc.text().len(), |r| r.end);
                    (s, e)
                });
                self.with_doc_mut(|d| d.set_selection(s, e.max(s)));
                self.outdent(tab_w);
                let pos = self.with_doc(|d| first_non_ws_byte(d, lo));
                self.with_doc_mut(|d| d.set_cursor(pos));
                self.sync_cursor_only(false);
            }
            _ => {}
        }
    }

    fn vim_delete_chars_under(&self, count: usize, kctx: &mut KeyContext) {
        let range = self.with_doc(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let ls = doc.line_str(line).unwrap_or("");
            let mut end_b = col_b.min(ls.len());
            for _ in 0..count {
                if end_b >= ls.len() {
                    break;
                }
                end_b = next_char_boundary(ls, end_b);
            }
            head..doc.line_col_to_byte(line, end_b)
        });
        if range.start < range.end {
            let del = self.with_doc(|d| d.text()[range.clone()].to_owned());
            store_register(del, false, kctx);
            self.replace_byte_range(range, "");
        }
    }

    fn vim_delete_chars_before(&self, count: usize, kctx: &mut KeyContext) {
        let range = self.with_doc(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let ls = doc.line_str(line).unwrap_or("");
            let mut start_b = col_b.min(ls.len());
            for _ in 0..count {
                if start_b == 0 {
                    break;
                }
                start_b = prev_char_boundary(ls, start_b);
            }
            doc.line_col_to_byte(line, start_b)..head
        });
        if range.start < range.end {
            let del = self.with_doc(|d| d.text()[range.clone()].to_owned());
            store_register(del, false, kctx);
            self.replace_byte_range(range, "");
        }
    }

    fn vim_replace_chars(&self, ch: char, count: usize) {
        let range = self.with_doc(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let ls = doc.line_str(line).unwrap_or("");
            let mut end_b = col_b.min(ls.len());
            let mut actual = 0_usize;
            for _ in 0..count {
                if end_b >= ls.len() {
                    break;
                }
                end_b = next_char_boundary(ls, end_b);
                actual += 1;
            }
            (head..doc.line_col_to_byte(line, end_b), actual)
        });
        if range.1 > 0 {
            let replacement: String = std::iter::repeat_n(ch, range.1).collect();
            let start = range.0.start;
            self.replace_byte_range(range.0, &replacement);
            let final_pos = start + replacement.len() - ch.len_utf8();
            self.with_doc_mut(|d| d.set_cursor(final_pos));
            self.sync_cursor_only(false);
        }
    }

    fn vim_paste(&self, after: bool, count: usize) {
        let (reg_text, linewise) = load_register();
        if reg_text.is_empty() {
            return;
        }
        let clean = reg_text.trim_end_matches('\n');
        if linewise {
            let block: String = (0..count).map(|_| clean).collect::<Vec<_>>().join("\n");
            let (insert_at, payload, target_line) = self.with_doc(|doc| {
                let line = doc.primary_line_col().0;
                if after {
                    let end = doc.line_range(line).map_or(doc.text().len(), |r| r.end);
                    (end, format!("\n{block}"), line + 1)
                } else {
                    let start = doc.line_col_to_byte(line, 0);
                    (start, format!("{block}\n"), line)
                }
            });
            self.replace_byte_range(insert_at..insert_at, &payload);
            let pos = self.with_doc(|d| first_non_ws_byte(d, target_line));
            self.with_doc_mut(|d| d.set_cursor(pos));
            self.sync_cursor_only(true);
        } else {
            let payload: String = reg_text.repeat(count);
            let insert_at = self.with_doc(|doc| {
                let head = doc.primary_cursor().head;
                if after {
                    let (line, col_b) = doc.byte_to_line_col(head);
                    let ls = doc.line_str(line).unwrap_or("");
                    if col_b < ls.len() {
                        doc.line_col_to_byte(line, next_char_boundary(ls, col_b))
                    } else {
                        head
                    }
                } else {
                    head
                }
            });
            self.replace_byte_range(insert_at..insert_at, &payload);
            if let Some(last_ch) = payload.chars().next_back() {
                let end_cursor = insert_at + payload.len() - last_ch.len_utf8();
                self.with_doc_mut(|d| d.set_cursor(end_cursor));
                self.sync_cursor_only(true);
            }
        }
    }

    fn vim_join_lines(&self, count: usize) {
        let joins = count.max(1);
        for _ in 0..joins {
            let next_edit = self.with_doc(|doc| {
                let line = doc.primary_line_col().0;
                if line + 1 >= doc.line_count() {
                    return None;
                }
                let cur_end = doc.line_range(line)?.end;
                let next_start = doc.line_col_to_byte(line + 1, 0);
                let next_str = doc.line_str(line + 1).unwrap_or("");
                let ws_len: usize = next_str
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .map(char::len_utf8)
                    .sum();
                let cur_str = doc.line_str(line).unwrap_or("");
                let sep =
                    if cur_str.is_empty() || cur_str.ends_with(' ') || next_str.trim().is_empty() {
                        ""
                    } else {
                        " "
                    };
                Some((cur_end..(next_start + ws_len), sep, cur_end))
            });
            let Some((range, sep, cursor_pos)) = next_edit else {
                break;
            };
            self.replace_byte_range(range, sep);
            self.with_doc_mut(|d| d.set_cursor(cursor_pos));
            self.sync_cursor_only(false);
        }
    }

    fn vim_toggle_case_under(&self, count: usize) {
        let edit = self.with_doc(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let ls = doc.line_str(line).unwrap_or("");
            let mut end_b = col_b.min(ls.len());
            for _ in 0..count {
                if end_b >= ls.len() {
                    break;
                }
                end_b = next_char_boundary(ls, end_b);
            }
            let slice = &ls[col_b.min(ls.len())..end_b];
            (
                head..doc.line_col_to_byte(line, end_b),
                toggle_case_str(slice),
            )
        });
        if edit.0.start < edit.0.end {
            self.replace_byte_range(edit.0, &edit.1);
            self.clamp_normal_cursor();
        }
    }

    fn vim_half_page(&self, down: bool, count: usize, cfg: CodeEditorConfig) {
        let lh = line_height_for_font(
            cfg.font_size_signal
                .map_or_else(|| self.font_size.get_untracked(), Signal::get_untracked),
        );
        let half = ((self.viewport_height.get_untracked() / lh.max(1.0)) as usize / 2).max(4);
        let delta = half.saturating_mul(count);
        self.with_doc_mut(|doc| {
            let cur = doc.primary_line_col().0;
            let max_line = doc.line_count().saturating_sub(1);
            let next = if down {
                (cur + delta).min(max_line)
            } else {
                cur.saturating_sub(delta)
            };
            doc.set_cursor(first_non_ws_byte(doc, next));
        });
        self.sync_cursor_only(true);
    }

    fn visual_move_half_page(
        &self,
        down: bool,
        count: usize,
        cfg: CodeEditorConfig,
        mode: VimMode,
    ) {
        let lh = line_height_for_font(
            cfg.font_size_signal
                .map_or_else(|| self.font_size.get_untracked(), Signal::get_untracked),
        );
        let half = ((self.viewport_height.get_untracked() / lh.max(1.0)) as usize / 2).max(4);
        let delta = half.saturating_mul(count);
        let target = self.with_doc(|doc| {
            let cur = doc.byte_to_line_col(self.visual_head_char_pos(mode)).0;
            let max_line = doc.line_count().saturating_sub(1);
            let next = if down {
                (cur + delta).min(max_line)
            } else {
                cur.saturating_sub(delta)
            };
            first_non_ws_byte(doc, next)
        });
        self.update_visual_head(target, mode);
    }

    fn visual_head_char_pos(&self, mode: VimMode) -> usize {
        self.with_doc(|doc| {
            let c = doc.primary_cursor();
            if mode == VimMode::Visual && c.head > c.anchor {
                let (ln, cb) = doc.byte_to_line_col(c.head);
                let ls = doc.line_str(ln).unwrap_or("");
                if cb > 0 {
                    return doc.line_col_to_byte(ln, prev_char_boundary(ls, cb.min(ls.len())));
                }
            }
            c.head
        })
    }

    fn update_visual_head(&self, target: usize, mode: VimMode) {
        if mode == VimMode::VisualLine {
            let anchor_line = self.vim_state.borrow().visual_anchor_line;
            let target_line = self.with_doc(|d| d.byte_to_line_col(target).0);
            self.select_visual_lines(anchor_line, target_line);
        } else {
            let anchor = self.vim_state.borrow().visual_anchor;
            self.with_doc_mut(|doc| {
                if target >= anchor {
                    let end = next_char_on_line_or_eof(doc, target);
                    doc.set_selection(anchor, end);
                } else {
                    let a_end = next_char_on_line_or_eof(doc, anchor);
                    doc.set_selection(a_end, target);
                }
            });
            self.sync_cursor_only(true);
        }
    }

    fn select_visual_lines(&self, anchor_line: usize, head_line: usize) {
        self.with_doc_mut(|doc| {
            let max_ln = doc.line_count().saturating_sub(1);
            let a = anchor_line.min(max_ln);
            let h = head_line.min(max_ln);
            let (lo, hi) = (a.min(h), a.max(h));
            let s = doc.line_col_to_byte(lo, 0);
            let e = doc.line_full_range(hi).map_or(doc.text().len(), |r| r.end);
            if h >= a {
                doc.set_selection(s, e);
            } else {
                doc.set_selection(e, s);
            }
        });
        self.sync_cursor_only(true);
    }

    fn visual_selection_range(&self, mode: VimMode) -> (Range<usize>, bool) {
        let c = self.with_doc(CodeDocument::primary_cursor);
        (c.start()..c.end(), mode == VimMode::VisualLine)
    }

    fn exit_visual_to_normal(&self) {
        let pos = self.visual_head_char_pos(self.vim_mode.get_untracked());
        self.with_doc_mut(|d| d.set_cursor(pos));
        self.clamp_normal_cursor();
        self.set_vim_mode(VimMode::Normal);
    }

    fn clamp_normal_cursor(&self) {
        self.with_doc_mut(|doc| {
            let head = doc.primary_cursor().head;
            let (line, col_b) = doc.byte_to_line_col(head);
            let ls = doc.line_str(line).unwrap_or("");
            if !ls.is_empty() && col_b >= ls.len() {
                let clamped = prev_char_boundary(ls, ls.len());
                doc.set_cursor(doc.line_col_to_byte(line, clamped));
            }
        });
        self.sync_cursor_only(false);
    }
}

// =========================================================================
// Pure Vim Motion & Text-Object Resolvers
// =========================================================================

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let i = idx.min(s.len());
    if i >= s.len() {
        return s.len();
    }
    let ch = s[i..].chars().next().unwrap_or(' ');
    (i + ch.len_utf8()).min(s.len())
}

fn next_char_on_line_or_eof(doc: &CodeDocument, byte: usize) -> usize {
    let (line, col_b) = doc.byte_to_line_col(byte);
    let ls = doc.line_str(line).unwrap_or("");
    if col_b < ls.len() {
        doc.line_col_to_byte(line, next_char_boundary(ls, col_b))
    } else {
        byte
    }
}

fn first_non_ws_byte(doc: &CodeDocument, line: usize) -> usize {
    let clamped = line.min(doc.line_count().saturating_sub(1));
    let ls = doc.line_str(clamped).unwrap_or("");
    let col_b: usize = ls
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(char::len_utf8)
        .sum();
    let clamped_b = if !ls.is_empty() && col_b >= ls.len() {
        prev_char_boundary(ls, ls.len())
    } else {
        col_b
    };
    doc.line_col_to_byte(clamped, clamped_b)
}

fn last_char_byte(doc: &CodeDocument, line: usize) -> usize {
    let clamped = line.min(doc.line_count().saturating_sub(1));
    let ls = doc.line_str(clamped).unwrap_or("");
    if ls.is_empty() {
        doc.line_col_to_byte(clamped, 0)
    } else {
        doc.line_col_to_byte(clamped, prev_char_boundary(ls, ls.len()))
    }
}

fn char_class(ch: char) -> u8 {
    if ch.is_whitespace() {
        0
    } else if ch.is_alphanumeric() || ch == '_' {
        1
    } else {
        2
    }
}

fn resolve_motion_char(
    doc: &CodeDocument,
    pos: usize,
    ch: char,
    count: usize,
    has_count: bool,
    last_find: Option<(FindKind, char)>,
    for_change: bool,
) -> Option<(usize, bool, bool)> {
    let text = doc.text();
    let line_count = doc.line_count().max(1);
    let (cur_line, cur_col_b) = doc.byte_to_line_col(pos);
    let cur_line_str = doc.line_str(cur_line).unwrap_or("");

    match ch {
        'h' => {
            let mut b = cur_col_b.min(cur_line_str.len());
            for _ in 0..count {
                b = prev_char_boundary(cur_line_str, b);
            }
            Some((doc.line_col_to_byte(cur_line, b), false, false))
        }
        'l' => {
            let mut b = cur_col_b.min(cur_line_str.len());
            let max_b = if cur_line_str.is_empty() {
                0
            } else {
                prev_char_boundary(cur_line_str, cur_line_str.len())
            };
            for _ in 0..count {
                let next = next_char_boundary(cur_line_str, b);
                if next > max_b {
                    b = max_b;
                    break;
                }
                b = next;
            }
            Some((doc.line_col_to_byte(cur_line, b), false, false))
        }
        'j' => {
            let next_line = (cur_line + count).min(line_count - 1);
            let col_chars = cur_line_str[..cur_col_b.min(cur_line_str.len())]
                .chars()
                .count();
            let target_str = doc.line_str(next_line).unwrap_or("");
            let target_max_chars = target_str.chars().count().saturating_sub(1);
            let clamped_chars = col_chars.min(target_max_chars);
            Some((
                doc.line_col_chars_to_byte(next_line, clamped_chars),
                true,
                true,
            ))
        }
        'k' => {
            let next_line = cur_line.saturating_sub(count);
            let col_chars = cur_line_str[..cur_col_b.min(cur_line_str.len())]
                .chars()
                .count();
            let target_str = doc.line_str(next_line).unwrap_or("");
            let target_max_chars = target_str.chars().count().saturating_sub(1);
            let clamped_chars = col_chars.min(target_max_chars);
            Some((
                doc.line_col_chars_to_byte(next_line, clamped_chars),
                true,
                true,
            ))
        }
        '0' => Some((doc.line_col_to_byte(cur_line, 0), false, false)),
        '^' => Some((first_non_ws_byte(doc, cur_line), false, false)),
        '$' => {
            let target_line = (cur_line + count.saturating_sub(1)).min(line_count - 1);
            Some((last_char_byte(doc, target_line), true, false))
        }
        'G' => {
            let target_line = if has_count {
                count.saturating_sub(1).min(line_count - 1)
            } else {
                line_count - 1
            };
            Some((first_non_ws_byte(doc, target_line), true, true))
        }
        'w' | 'W' => {
            let big = ch == 'W';
            if for_change && count == 1 {
                // Authentic Vim quirk: `cw` acts like `ce` when starting on a non-whitespace word!
                if let Some(ch_here) = text[pos..].chars().next()
                    && !ch_here.is_whitespace()
                {
                    let end = word_end_forward(text, pos, big, 1);
                    return Some((end, true, false));
                }
            }
            let target = word_forward(text, pos, big, count);
            Some((target, false, false))
        }
        'b' | 'B' => {
            let target = word_backward(text, pos, ch == 'B', count);
            Some((target, false, false))
        }
        'e' | 'E' => {
            let target = word_end_forward(text, pos, ch == 'E', count);
            Some((target, true, false))
        }
        ';' => {
            let (kind, target_ch) = last_find?;
            find_char_motion(doc, pos, kind, target_ch, count)
        }
        ',' => {
            let (kind, target_ch) = last_find?;
            find_char_motion(doc, pos, kind.reversed(), target_ch, count)
        }
        '%' => matching_bracket_motion(doc, pos).map(|t| (t, true, false)),
        '{' => {
            let mut ln = cur_line;
            for _ in 0..count {
                while ln > 0 && doc.line_str(ln - 1).is_some_and(|s| s.trim().is_empty()) {
                    ln -= 1;
                }
                while ln > 0 && !doc.line_str(ln - 1).is_some_and(|s| s.trim().is_empty()) {
                    ln -= 1;
                }
                ln = ln.saturating_sub(1);
            }
            Some((doc.line_col_to_byte(ln, 0), false, true))
        }
        '}' => {
            let mut ln = cur_line;
            for _ in 0..count {
                while ln + 1 < line_count
                    && doc.line_str(ln + 1).is_some_and(|s| s.trim().is_empty())
                {
                    ln += 1;
                }
                while ln + 1 < line_count
                    && !doc.line_str(ln + 1).is_some_and(|s| s.trim().is_empty())
                {
                    ln += 1;
                }
                if ln + 1 < line_count {
                    ln += 1;
                }
            }
            Some((doc.line_col_to_byte(ln, 0), false, true))
        }
        _ => None,
    }
}

fn word_forward(text: &str, mut pos: usize, big_word: bool, count: usize) -> usize {
    for _ in 0..count {
        if pos >= text.len() {
            break;
        }
        let first = text[pos..].chars().next().unwrap_or(' ');
        if !first.is_whitespace() {
            let cls = char_class(first);
            while pos < text.len() {
                let c = text[pos..].chars().next().unwrap_or(' ');
                if c.is_whitespace() || (!big_word && char_class(c) != cls) {
                    break;
                }
                pos += c.len_utf8();
            }
        }
        while pos < text.len() {
            let c = text[pos..].chars().next().unwrap_or(' ');
            if !c.is_whitespace() {
                break;
            }
            pos += c.len_utf8();
        }
    }
    pos.min(text.len())
}

fn word_backward(text: &str, mut pos: usize, big_word: bool, count: usize) -> usize {
    for _ in 0..count {
        if pos == 0 {
            break;
        }
        pos = prev_char_boundary(text, pos);
        while pos > 0 && text[pos..].chars().next().is_some_and(char::is_whitespace) {
            pos = prev_char_boundary(text, pos);
        }
        let cls = text[pos..].chars().next().map_or(0, char_class);
        while pos > 0 {
            let p = prev_char_boundary(text, pos);
            let c = text[p..].chars().next().unwrap_or(' ');
            if c.is_whitespace() || (!big_word && char_class(c) != cls) {
                break;
            }
            pos = p;
        }
    }
    pos
}

fn word_end_forward(text: &str, mut pos: usize, big_word: bool, count: usize) -> usize {
    for _ in 0..count {
        if pos >= text.len() {
            break;
        }
        let next = next_char_boundary(text, pos);
        if next >= text.len() {
            return pos;
        }
        pos = next;
        while pos < text.len() && text[pos..].chars().next().is_some_and(char::is_whitespace) {
            pos = next_char_boundary(text, pos);
        }
        if pos >= text.len() {
            return prev_char_boundary(text, text.len());
        }
        let cls = text[pos..].chars().next().map_or(0, char_class);
        loop {
            let step_pos = next_char_boundary(text, pos);
            if step_pos >= text.len() {
                break;
            }
            let c = text[step_pos..].chars().next().unwrap_or(' ');
            if c.is_whitespace() || (!big_word && char_class(c) != cls) {
                break;
            }
            pos = step_pos;
        }
    }
    pos
}

fn find_char_motion(
    doc: &CodeDocument,
    pos: usize,
    kind: FindKind,
    target: char,
    count: usize,
) -> Option<(usize, bool, bool)> {
    let (line, col_b) = doc.byte_to_line_col(pos);
    let ls = doc.line_str(line)?;
    let clamped = col_b.min(ls.len());
    let mut found_col: Option<usize> = None;
    let mut rem = count.max(1);

    match kind {
        FindKind::ForwardOn | FindKind::ForwardTill => {
            let start_search = next_char_boundary(ls, clamped);
            for (rel, ch) in ls[start_search..].char_indices() {
                if ch == target {
                    rem -= 1;
                    if rem == 0 {
                        let abs_col = start_search + rel;
                        found_col = Some(if kind == FindKind::ForwardTill {
                            prev_char_boundary(ls, abs_col)
                        } else {
                            abs_col
                        });
                        break;
                    }
                }
            }
        }
        FindKind::BackwardOn | FindKind::BackwardTill => {
            for (idx, ch) in ls[..clamped].char_indices().rev() {
                if ch == target {
                    rem -= 1;
                    if rem == 0 {
                        found_col = Some(if kind == FindKind::BackwardTill {
                            next_char_boundary(ls, idx)
                        } else {
                            idx
                        });
                        break;
                    }
                }
            }
        }
    }

    found_col.map(|col| (doc.line_col_to_byte(line, col), true, false))
}

fn matching_bracket_motion(doc: &CodeDocument, pos: usize) -> Option<usize> {
    let text = doc.text();
    let (line, col_b) = doc.byte_to_line_col(pos);
    let ls = doc.line_str(line)?;
    let line_start = doc.line_col_to_byte(line, 0);

    // Search forward from cursor on current line for a bracket (authentic Vim `%`).
    let mut bracket_pos = None;
    let mut bracket_ch = ' ';
    for (rel, ch) in ls[col_b.min(ls.len())..].char_indices() {
        if matches!(ch, '(' | ')' | '[' | ']' | '{' | '}') {
            bracket_pos = Some(line_start + col_b.min(ls.len()) + rel);
            bracket_ch = ch;
            break;
        }
    }
    let start = bracket_pos?;
    let (open, close, forward) = match bracket_ch {
        '(' => ('(', ')', true),
        ')' => ('(', ')', false),
        '[' => ('[', ']', true),
        ']' => ('[', ']', false),
        '{' => ('{', '}', true),
        '}' => ('{', '}', false),
        _ => return None,
    };

    let mut depth = 0_i32;
    if forward {
        for (rel, ch) in text[start..].char_indices() {
            if ch == open {
                depth += 1;
            } else if ch == close {
                depth -= 1;
                if depth == 0 {
                    return Some(start + rel);
                }
            }
        }
    } else {
        for (idx, ch) in text[..=start].char_indices().rev() {
            if ch == close {
                depth += 1;
            } else if ch == open {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
        }
    }
    None
}

fn resolve_text_object(
    doc: &CodeDocument,
    pos: usize,
    obj: char,
    around: bool,
) -> Option<Range<usize>> {
    let text = doc.text();
    match obj {
        'w' => {
            let r = doc.word_range_at(pos);
            if r.start == r.end {
                return None;
            }
            if !around {
                return Some(r);
            }
            let mut end = r.end;
            while end < text.len()
                && text[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c == ' ' || c == '\t')
            {
                end += 1;
            }
            if end > r.end {
                Some(r.start..end)
            } else {
                let mut start = r.start;
                while start > 0 && matches!(text.as_bytes()[start - 1], b' ' | b'\t') {
                    start -= 1;
                }
                Some(start..r.end)
            }
        }
        '"' | '\'' | '`' => {
            let (line, col_b) = doc.byte_to_line_col(pos);
            let ls = doc.line_str(line)?;
            let line_start = doc.line_col_to_byte(line, 0);
            let quote_positions: Vec<usize> = ls
                .char_indices()
                .filter_map(|(i, c)| (c == obj).then_some(i))
                .collect();
            for pair in quote_positions.as_chunks::<2>().0 {
                let (q1, q2) = (pair[0], pair[1]);
                if col_b <= q2 {
                    return if around {
                        Some((line_start + q1)..(line_start + q2 + obj.len_utf8()))
                    } else {
                        Some((line_start + q1 + obj.len_utf8())..(line_start + q2))
                    };
                }
            }
            None
        }
        '(' | ')' | 'b' => find_delimited_object(text, pos, '(', ')', around),
        '[' | ']' => find_delimited_object(text, pos, '[', ']', around),
        '{' | '}' | 'B' => find_delimited_object(text, pos, '{', '}', around),
        '<' | '>' => find_delimited_object(text, pos, '<', '>', around),
        _ => None,
    }
}

fn find_delimited_object(
    text: &str,
    pos: usize,
    open: char,
    close: char,
    around: bool,
) -> Option<Range<usize>> {
    let clamped = pos.min(text.len());
    // Walk backward from `clamped` to find the nearest unmatched `open`.
    let mut depth = 0_i32;
    let mut open_pos = None;
    for (idx, ch) in text[..=clamped.min(text.len().saturating_sub(1))]
        .char_indices()
        .rev()
    {
        if ch == close && idx != clamped {
            depth += 1;
        } else if ch == open {
            if depth == 0 {
                open_pos = Some(idx);
                break;
            }
            depth -= 1;
        }
    }
    let start = open_pos?;
    let mut fwd_depth = 0_i32;
    for (rel, ch) in text[start..].char_indices() {
        if ch == open {
            fwd_depth += 1;
        } else if ch == close {
            fwd_depth -= 1;
            if fwd_depth == 0 {
                let end = start + rel;
                return if around {
                    Some(start..(end + close.len_utf8()))
                } else {
                    Some((start + open.len_utf8())..end)
                };
            }
        }
    }
    None
}

fn toggle_case_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_uppercase() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        } else if ch.is_lowercase() {
            for uc in ch.to_uppercase() {
                out.push(uc);
            }
        } else {
            out.push(ch);
        }
    }
    out
}
