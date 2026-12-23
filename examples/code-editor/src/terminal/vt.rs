//! Pure-Rust VT100 / xterm-256color / `TrueColor` ANSI terminal screen & escape-sequence parser.
//!
//! Cross-platform with zero external dependencies: maintains primary & alternate screen buffers
//! (`?1049h`/`l`), bounded scrollback history, SGR 16/256/24-bit RGB attributes, CSI cursor/erase/
//! insert/delete/scroll-region operations, OSC window titles, and CPR (`CSI 6 n`) replies.

use std::collections::VecDeque;
use std::sync::OnceLock;

use iney::prelude::*;
use iney::text::{RichSpan, RichText};

const MAX_SCROLLBACK: usize = 2000;
const MIN_COLS: usize = 10;
const MAX_COLS: usize = 400;
const MIN_ROWS: usize = 4;
const MAX_ROWS: usize = 120;

pub const CELL_BOLD: u8 = 1 << 0;
pub const CELL_DIM: u8 = 1 << 1;
pub const CELL_ITALIC: u8 = 1 << 2;
pub const CELL_UNDERLINE: u8 = 1 << 3;
pub const CELL_INVERSE: u8 = 1 << 4;
pub const CELL_STRIKETHROUGH: u8 = 1 << 5;

/// Semantic ANSI / 256-color / 24-bit RGB cell color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TermColor {
    #[default]
    DefaultFg,
    DefaultBg,
    Ansi(u8),
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// Theme-aware 16-color ANSI palette built in perceptual `OKLCH`.
#[derive(Debug, Clone, Copy)]
pub struct TermPalette {
    pub default_fg: Color,
    pub default_bg: Color,
    pub cursor_bg: Color,
    pub cursor_fg: Color,
    pub ansi: [Color; 16],
}

impl TermPalette {
    #[must_use]
    pub fn for_theme(t: &ThemeTokens) -> Self {
        static LIGHT_ANSI: OnceLock<[Color; 16]> = OnceLock::new();
        static DARK_ANSI: OnceLock<[Color; 16]> = OnceLock::new();

        let ansi = if t.scheme == ColorScheme::Light {
            *LIGHT_ANSI.get_or_init(|| {
                [
                    Color::oklch(0.24, 0.015, 255.0), // 0 black
                    Color::oklch(0.52, 0.20, 24.0),   // 1 red
                    Color::oklch(0.48, 0.16, 148.0),  // 2 green
                    Color::oklch(0.54, 0.16, 78.0),   // 3 yellow
                    Color::oklch(0.50, 0.19, 255.0),  // 4 blue
                    Color::oklch(0.52, 0.20, 315.0),  // 5 magenta
                    Color::oklch(0.49, 0.14, 205.0),  // 6 cyan
                    Color::oklch(0.68, 0.012, 255.0), // 7 white
                    Color::oklch(0.48, 0.015, 255.0), // 8 bright black
                    Color::oklch(0.58, 0.22, 24.0),   // 9 bright red
                    Color::oklch(0.54, 0.18, 148.0),  // 10 bright green
                    Color::oklch(0.60, 0.18, 78.0),   // 11 bright yellow
                    Color::oklch(0.56, 0.21, 255.0),  // 12 bright blue
                    Color::oklch(0.58, 0.22, 315.0),  // 13 bright magenta
                    Color::oklch(0.55, 0.16, 205.0),  // 14 bright cyan
                    Color::oklch(0.20, 0.010, 255.0), // 15 bright white
                ]
            })
        } else {
            *DARK_ANSI.get_or_init(|| {
                [
                    Color::oklch(0.28, 0.014, 255.0), // 0 black
                    Color::oklch(0.68, 0.19, 24.0),   // 1 red
                    Color::oklch(0.74, 0.16, 148.0),  // 2 green
                    Color::oklch(0.80, 0.15, 84.0),   // 3 yellow
                    Color::oklch(0.70, 0.17, 255.0),  // 4 blue
                    Color::oklch(0.73, 0.18, 315.0),  // 5 magenta
                    Color::oklch(0.76, 0.13, 205.0),  // 6 cyan
                    Color::oklch(0.84, 0.010, 255.0), // 7 white
                    Color::oklch(0.52, 0.018, 255.0), // 8 bright black
                    Color::oklch(0.76, 0.20, 24.0),   // 9 bright red
                    Color::oklch(0.82, 0.17, 148.0),  // 10 bright green
                    Color::oklch(0.88, 0.16, 84.0),   // 11 bright yellow
                    Color::oklch(0.78, 0.18, 255.0),  // 12 bright blue
                    Color::oklch(0.80, 0.19, 315.0),  // 13 bright magenta
                    Color::oklch(0.84, 0.14, 205.0),  // 14 bright cyan
                    Color::oklch(0.96, 0.006, 255.0), // 15 bright white
                ]
            })
        };
        Self {
            default_fg: t.text,
            default_bg: t.bg,
            cursor_bg: t.accent,
            cursor_fg: t.accent_fg,
            ansi,
        }
    }

    #[must_use]
    pub fn resolve(&self, color: TermColor, is_fg: bool) -> Option<Color> {
        match color {
            TermColor::DefaultFg => is_fg.then_some(self.default_fg),
            TermColor::DefaultBg => (!is_fg).then_some(self.default_bg),
            TermColor::Ansi(idx) => Some(self.ansi[usize::from(idx & 0x0F)]),
            TermColor::Indexed(idx) => Some(self.resolve_256(idx)),
            TermColor::Rgb(r, g, b) => Some(Color::from_rgba8(r, g, b, 255)),
        }
    }

    fn resolve_256(&self, idx: u8) -> Color {
        if idx < 16 {
            return self.ansi[usize::from(idx)];
        }
        if idx < 232 {
            let n = idx - 16;
            let r = n / 36;
            let g = (n / 6) % 6;
            let b = n % 6;
            let to_u8 = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            return Color::from_rgba8(to_u8(r), to_u8(g), to_u8(b), 255);
        }
        let gray = 8 + (idx - 232) * 10;
        Color::from_rgba8(gray, gray, gray, 255)
    }
}

/// One cell in the terminal grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermCell {
    pub ch: char,
    pub fg: TermColor,
    pub bg: TermColor,
    pub flags: u8,
}

impl Default for TermCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: TermColor::DefaultFg,
            bg: TermColor::DefaultBg,
            flags: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct CellAttrs {
    fg: TermColor,
    bg: TermColor,
    flags: u8,
}

impl CellAttrs {
    fn blank_cell(self) -> TermCell {
        TermCell {
            ch: ' ',
            fg: self.fg,
            bg: self.bg,
            flags: 0,
        }
    }
}

#[derive(Debug, Clone)]
struct AltBackup {
    grid: Vec<Vec<TermCell>>,
    cursor_row: usize,
    cursor_col: usize,
    pending_wrap: bool,
    scroll_top: usize,
    scroll_bottom: usize,
    attrs: CellAttrs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParserState {
    Ground,
    Escape,
    EscapeSkipOne,
    Csi,
    Osc,
    OscEsc,
    Dcs,
    DcsEsc,
}

/// Complete VT100/xterm screen state + streaming byte parser.
#[derive(Debug)]
pub struct TerminalScreen {
    cols: usize,
    rows: usize,
    grid: Vec<Vec<TermCell>>,
    scrollback: VecDeque<Vec<TermCell>>,
    alt_backup: Option<AltBackup>,
    cursor_row: usize,
    cursor_col: usize,
    pending_wrap: bool,
    saved_cursor: (usize, usize),
    scroll_top: usize,
    scroll_bottom: usize,
    attrs: CellAttrs,
    cursor_visible: bool,
    bracketed_paste: bool,
    app_cursor_keys: bool,
    scroll_offset: usize,
    title: String,
    state: ParserState,
    csi_buf: Vec<u8>,
    osc_buf: Vec<u8>,
    utf8_buf: [u8; 4],
    utf8_len: usize,
    utf8_expected: usize,
}

impl TerminalScreen {
    #[must_use]
    pub fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.clamp(MIN_COLS, MAX_COLS);
        let rows = rows.clamp(MIN_ROWS, MAX_ROWS);
        let grid = vec![vec![TermCell::default(); cols]; rows];
        Self {
            cols,
            rows,
            grid,
            scrollback: VecDeque::new(),
            alt_backup: None,
            cursor_row: 0,
            cursor_col: 0,
            pending_wrap: false,
            saved_cursor: (0, 0),
            scroll_top: 0,
            scroll_bottom: rows - 1,
            attrs: CellAttrs {
                fg: TermColor::DefaultFg,
                bg: TermColor::DefaultBg,
                flags: 0,
            },
            cursor_visible: true,
            bracketed_paste: false,
            app_cursor_keys: false,
            scroll_offset: 0,
            title: String::new(),
            state: ParserState::Ground,
            csi_buf: Vec::with_capacity(32),
            osc_buf: Vec::with_capacity(64),
            utf8_buf: [0; 4],
            utf8_len: 0,
            utf8_expected: 0,
        }
    }

    #[must_use]
    pub const fn cols(&self) -> usize {
        self.cols
    }

    #[must_use]
    pub const fn rows(&self) -> usize {
        self.rows
    }

    #[cfg(test)]
    #[must_use]
    pub const fn cursor(&self) -> (usize, usize, bool) {
        (self.cursor_row, self.cursor_col, self.cursor_visible)
    }

    #[must_use]
    pub const fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    #[must_use]
    pub const fn app_cursor_keys(&self) -> bool {
        self.app_cursor_keys
    }

    #[must_use]
    pub const fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    #[must_use]
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn scroll_by(&mut self, delta_lines: isize) {
        if self.alt_backup.is_some() {
            self.scroll_offset = 0;
            return;
        }
        let max_off = self.scrollback.len();
        if delta_lines > 0 {
            self.scroll_offset = self
                .scroll_offset
                .saturating_add(delta_lines.unsigned_abs())
                .min(max_off);
        } else {
            self.scroll_offset = self
                .scroll_offset
                .saturating_sub(delta_lines.unsigned_abs());
        }
    }

    pub fn reset_scroll(&mut self) {
        self.scroll_offset = 0;
    }

    /// Clears the visible screen and scrollback history (keeps prompt clean on `Clear`).
    pub fn clear_all(&mut self) {
        self.scrollback.clear();
        self.scroll_offset = 0;
        let blank = self.attrs.blank_cell();
        for row in &mut self.grid {
            row.fill(blank);
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.pending_wrap = false;
    }

    /// Resizes the terminal grid cleanly while preserving visible content.
    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.clamp(MIN_COLS, MAX_COLS);
        let new_rows = new_rows.clamp(MIN_ROWS, MAX_ROWS);
        if new_cols == self.cols && new_rows == self.rows {
            return;
        }
        for row in &mut self.grid {
            row.resize(new_cols, TermCell::default());
        }
        if new_rows > self.rows {
            let add = new_rows - self.rows;
            for _ in 0..add {
                self.grid.push(vec![TermCell::default(); new_cols]);
            }
        } else if new_rows < self.rows {
            let mut drop_n = self.rows - new_rows;
            // Prefer pushing top rows into scrollback before cropping bottom empty lines if cursor is low.
            while drop_n > 0 && self.cursor_row >= new_rows {
                if !self.grid.is_empty() {
                    let top = self.grid.remove(0);
                    if self.alt_backup.is_none() {
                        let _ = self.push_scrollback_recycle(top);
                    }
                    self.cursor_row = self.cursor_row.saturating_sub(1);
                }
                drop_n -= 1;
            }
            self.grid.truncate(new_rows);
            while self.grid.len() < new_rows {
                self.grid.push(vec![TermCell::default(); new_cols]);
            }
        }
        self.cols = new_cols;
        self.rows = new_rows;
        self.cursor_row = self.cursor_row.min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
        self.pending_wrap = false;
        self.scroll_top = 0;
        self.scroll_bottom = new_rows - 1;
        self.scroll_offset = self.scroll_offset.min(self.scrollback.len());
    }

    /// Feeds raw PTY output bytes into the emulator. Returns any protocol reply bytes (e.g. CPR)
    /// that should be written back to the PTY.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut replies = Vec::new();
        for &b in bytes {
            self.feed_byte(b, &mut replies);
        }
        replies
    }

    fn feed_byte(&mut self, b: u8, replies: &mut Vec<u8>) {
        match self.state {
            ParserState::Ground => self.handle_ground(b),
            ParserState::Escape => self.handle_escape(b),
            ParserState::EscapeSkipOne => {
                self.state = ParserState::Ground;
            }
            ParserState::Csi => self.handle_csi(b, replies),
            ParserState::Osc => self.handle_osc(b),
            ParserState::OscEsc => {
                if b == b'\\' {
                    self.finish_osc();
                    self.state = ParserState::Ground;
                } else {
                    self.state = ParserState::Osc;
                    self.handle_osc(b);
                }
            }
            ParserState::Dcs => {
                if b == 0x1B {
                    self.state = ParserState::DcsEsc;
                } else if b == 0x07 {
                    self.state = ParserState::Ground;
                }
            }
            ParserState::DcsEsc => {
                self.state = if b == b'\\' {
                    ParserState::Ground
                } else {
                    ParserState::Dcs
                };
            }
        }
    }

    fn handle_ground(&mut self, b: u8) {
        // Complete multi-byte UTF-8 sequence if active.
        if self.utf8_expected > 0 {
            if (b & 0xC0) == 0x80 {
                self.utf8_buf[self.utf8_len] = b;
                self.utf8_len += 1;
                if self.utf8_len == self.utf8_expected {
                    let s = std::str::from_utf8(&self.utf8_buf[..self.utf8_len]).ok();
                    self.utf8_len = 0;
                    self.utf8_expected = 0;
                    if let Some(ch) = s.and_then(|st| st.chars().next()) {
                        self.put_char(ch);
                    }
                }
                return;
            }
            // Malformed continuation byte — reset and fall through.
            self.utf8_len = 0;
            self.utf8_expected = 0;
        }

        match b {
            0x08 => {
                self.pending_wrap = false;
                self.cursor_col = self.cursor_col.saturating_sub(1);
            }
            0x09 => {
                self.pending_wrap = false;
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next_tab.min(self.cols - 1);
            }
            0x0A..=0x0C => {
                self.pending_wrap = false;
                self.line_feed();
            }
            0x0D => {
                self.pending_wrap = false;
                self.cursor_col = 0;
            }
            0x1B => {
                self.state = ParserState::Escape;
            }
            0x20..=0x7E => {
                self.put_char(char::from(b));
            }
            0xC2..=0xDF => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_expected = 2;
            }
            0xE0..=0xEF => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_expected = 3;
            }
            0xF0..=0xF4 => {
                self.utf8_buf[0] = b;
                self.utf8_len = 1;
                self.utf8_expected = 4;
            }
            _ => {}
        }
    }

    fn handle_escape(&mut self, b: u8) {
        match b {
            b'[' => {
                self.csi_buf.clear();
                self.state = ParserState::Csi;
            }
            b']' => {
                self.osc_buf.clear();
                self.state = ParserState::Osc;
            }
            b'P' | b'^' | b'_' => {
                self.state = ParserState::Dcs;
            }
            b'(' | b')' | b'*' | b'+' => {
                self.state = ParserState::EscapeSkipOne;
            }
            b'7' => {
                self.saved_cursor = (self.cursor_row, self.cursor_col);
                self.state = ParserState::Ground;
            }
            b'8' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
                self.pending_wrap = false;
                self.state = ParserState::Ground;
            }
            b'D' => {
                self.line_feed();
                self.state = ParserState::Ground;
            }
            b'E' => {
                self.cursor_col = 0;
                self.line_feed();
                self.state = ParserState::Ground;
            }
            b'M' => {
                self.reverse_index();
                self.state = ParserState::Ground;
            }
            b'c' => {
                let (c, r) = (self.cols, self.rows);
                *self = Self::new(c, r);
            }
            _ => {
                self.state = ParserState::Ground;
            }
        }
    }

    fn handle_osc(&mut self, b: u8) {
        match b {
            0x07 => {
                self.finish_osc();
                self.state = ParserState::Ground;
            }
            0x1B => {
                self.state = ParserState::OscEsc;
            }
            _ => {
                if self.osc_buf.len() < 256 {
                    self.osc_buf.push(b);
                }
            }
        }
    }

    fn finish_osc(&mut self) {
        if let Ok(s) = std::str::from_utf8(&self.osc_buf)
            && let Some((code, rest)) = s.split_once(';')
            && matches!(code, "0" | "2")
        {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                self.title = trimmed.chars().take(48).collect();
            }
        }
        self.osc_buf.clear();
    }

    fn handle_csi(&mut self, b: u8, replies: &mut Vec<u8>) {
        // C0 controls inside CSI execute immediately without aborting sequence.
        if b < 0x20 {
            if b == 0x1B {
                self.state = ParserState::Escape;
            }
            return;
        }
        if (0x40..=0x7E).contains(&b) {
            let final_byte = b;
            let raw = std::mem::take(&mut self.csi_buf);
            self.state = ParserState::Ground;
            self.dispatch_csi(&raw, final_byte, replies);
        } else if self.csi_buf.len() < 128 {
            self.csi_buf.push(b);
        }
    }

    #[allow(clippy::too_many_lines)]
    fn dispatch_csi(&mut self, raw: &[u8], final_byte: u8, replies: &mut Vec<u8>) {
        let private = raw.first().copied() == Some(b'?');
        let slice = if private || matches!(raw.first(), Some(b'>' | b'<' | b'=')) {
            &raw[1..]
        } else {
            raw
        };
        let (param_buf, param_len) = parse_csi_params(slice);
        let params = &param_buf[..param_len];
        let p0 = params.first().copied().unwrap_or(0);
        let p0_nz = if p0 == 0 { 1 } else { p0 };
        let p1 = params.get(1).copied().unwrap_or(0);
        let p1_nz = if p1 == 0 { 1 } else { p1 };

        if private {
            match final_byte {
                b'h' | b'l' => {
                    let enable = final_byte == b'h';
                    for &mode in params {
                        self.set_dec_private_mode(mode, enable);
                    }
                }
                _ => {}
            }
            return;
        }

        match final_byte {
            b'A' => {
                self.pending_wrap = false;
                self.cursor_row = self.cursor_row.saturating_sub(p0_nz).max(self.scroll_top);
            }
            b'B' => {
                self.pending_wrap = false;
                self.cursor_row = (self.cursor_row + p0_nz).min(self.scroll_bottom);
            }
            b'C' => {
                self.pending_wrap = false;
                self.cursor_col = (self.cursor_col + p0_nz).min(self.cols - 1);
            }
            b'D' => {
                self.pending_wrap = false;
                self.cursor_col = self.cursor_col.saturating_sub(p0_nz);
            }
            b'E' => {
                self.pending_wrap = false;
                self.cursor_row = (self.cursor_row + p0_nz).min(self.scroll_bottom);
                self.cursor_col = 0;
            }
            b'F' => {
                self.pending_wrap = false;
                self.cursor_row = self.cursor_row.saturating_sub(p0_nz).max(self.scroll_top);
                self.cursor_col = 0;
            }
            b'G' | b'`' => {
                self.pending_wrap = false;
                self.cursor_col = p0_nz.saturating_sub(1).min(self.cols - 1);
            }
            b'H' | b'f' => {
                self.pending_wrap = false;
                self.cursor_row = p0_nz.saturating_sub(1).min(self.rows - 1);
                self.cursor_col = p1_nz.saturating_sub(1).min(self.cols - 1);
            }
            b'd' => {
                self.pending_wrap = false;
                self.cursor_row = p0_nz.saturating_sub(1).min(self.rows - 1);
            }
            b'J' => self.erase_in_display(p0),
            b'K' => self.erase_in_line(p0),
            b'X' => {
                let blank = self.attrs.blank_cell();
                let end = (self.cursor_col + p0_nz).min(self.cols);
                self.grid[self.cursor_row][self.cursor_col..end].fill(blank);
            }
            b'L' => self.insert_lines(p0_nz),
            b'M' => self.delete_lines(p0_nz),
            b'@' => self.insert_chars(p0_nz),
            b'P' => self.delete_chars(p0_nz),
            b'S' => self.scroll_up_region(p0_nz),
            b'T' => self.scroll_down_region(p0_nz),
            b'r' => {
                let top = p0_nz.saturating_sub(1).min(self.rows - 1);
                let bot = if p1 == 0 {
                    self.rows - 1
                } else {
                    p1.saturating_sub(1).min(self.rows - 1)
                };
                if top < bot {
                    self.scroll_top = top;
                    self.scroll_bottom = bot;
                    self.cursor_row = 0;
                    self.cursor_col = 0;
                    self.pending_wrap = false;
                }
            }
            b's' => {
                self.saved_cursor = (self.cursor_row, self.cursor_col);
            }
            b'u' => {
                self.cursor_row = self.saved_cursor.0.min(self.rows - 1);
                self.cursor_col = self.saved_cursor.1.min(self.cols - 1);
                self.pending_wrap = false;
            }
            b'm' => self.apply_sgr(params),
            b'n' if p0 == 6 => {
                // Report cursor position (1-based) so shells/fzf/prompts stay responsive.
                let reply = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                replies.extend_from_slice(reply.as_bytes());
            }
            _ => {}
        }
    }

    fn set_dec_private_mode(&mut self, mode: usize, enable: bool) {
        match mode {
            1 => self.app_cursor_keys = enable,
            25 => self.cursor_visible = enable,
            2004 => self.bracketed_paste = enable,
            47 | 1047 | 1049 => {
                if enable {
                    if self.alt_backup.is_none() {
                        let backup = AltBackup {
                            grid: std::mem::replace(
                                &mut self.grid,
                                vec![vec![TermCell::default(); self.cols]; self.rows],
                            ),
                            cursor_row: self.cursor_row,
                            cursor_col: self.cursor_col,
                            pending_wrap: self.pending_wrap,
                            scroll_top: self.scroll_top,
                            scroll_bottom: self.scroll_bottom,
                            attrs: self.attrs,
                        };
                        self.alt_backup = Some(backup);
                        self.cursor_row = 0;
                        self.cursor_col = 0;
                        self.pending_wrap = false;
                        self.scroll_top = 0;
                        self.scroll_bottom = self.rows - 1;
                        self.scroll_offset = 0;
                    }
                } else if let Some(mut backup) = self.alt_backup.take() {
                    // Adapt backed-up primary grid if window resized while inside alt screen.
                    for r in &mut backup.grid {
                        r.resize(self.cols, TermCell::default());
                    }
                    backup
                        .grid
                        .resize(self.rows, vec![TermCell::default(); self.cols]);
                    self.grid = backup.grid;
                    self.cursor_row = backup.cursor_row.min(self.rows - 1);
                    self.cursor_col = backup.cursor_col.min(self.cols - 1);
                    self.pending_wrap = backup.pending_wrap;
                    self.scroll_top = backup.scroll_top.min(self.rows - 1);
                    self.scroll_bottom = backup.scroll_bottom.min(self.rows - 1);
                    self.attrs = backup.attrs;
                }
            }
            _ => {}
        }
    }

    fn apply_sgr(&mut self, params: &[usize]) {
        if params.is_empty() {
            self.attrs = CellAttrs {
                fg: TermColor::DefaultFg,
                bg: TermColor::DefaultBg,
                flags: 0,
            };
            return;
        }
        let mut i = 0;
        while i < params.len() {
            match params[i] {
                0 => {
                    self.attrs = CellAttrs {
                        fg: TermColor::DefaultFg,
                        bg: TermColor::DefaultBg,
                        flags: 0,
                    };
                }
                1 => self.attrs.flags |= CELL_BOLD,
                2 => self.attrs.flags |= CELL_DIM,
                3 => self.attrs.flags |= CELL_ITALIC,
                4 => self.attrs.flags |= CELL_UNDERLINE,
                7 => self.attrs.flags |= CELL_INVERSE,
                9 => self.attrs.flags |= CELL_STRIKETHROUGH,
                22 => self.attrs.flags &= !(CELL_BOLD | CELL_DIM),
                23 => self.attrs.flags &= !CELL_ITALIC,
                24 => self.attrs.flags &= !CELL_UNDERLINE,
                27 => self.attrs.flags &= !CELL_INVERSE,
                29 => self.attrs.flags &= !CELL_STRIKETHROUGH,
                c @ 30..=37 => self.attrs.fg = TermColor::Ansi((c - 30) as u8),
                38 => {
                    if let Some((col, adv)) = parse_extended_color(&params[i + 1..]) {
                        self.attrs.fg = col;
                        i += adv;
                    }
                }
                39 => self.attrs.fg = TermColor::DefaultFg,
                c @ 40..=47 => self.attrs.bg = TermColor::Ansi((c - 40) as u8),
                48 => {
                    if let Some((col, adv)) = parse_extended_color(&params[i + 1..]) {
                        self.attrs.bg = col;
                        i += adv;
                    }
                }
                49 => self.attrs.bg = TermColor::DefaultBg,
                c @ 90..=97 => self.attrs.fg = TermColor::Ansi((c - 90 + 8) as u8),
                c @ 100..=107 => self.attrs.bg = TermColor::Ansi((c - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    fn put_char(&mut self, ch: char) {
        if self.pending_wrap {
            self.pending_wrap = false;
            self.cursor_col = 0;
            self.line_feed();
        }
        self.grid[self.cursor_row][self.cursor_col] = TermCell {
            ch,
            fg: self.attrs.fg,
            bg: self.attrs.bg,
            flags: self.attrs.flags,
        };
        if self.cursor_col + 1 >= self.cols {
            self.pending_wrap = true;
        } else {
            self.cursor_col += 1;
        }
    }

    fn line_feed(&mut self) {
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region(1);
        } else {
            self.cursor_row = self.cursor_row.saturating_sub(1);
        }
    }

    fn push_scrollback_recycle(&mut self, line: Vec<TermCell>) -> Option<Vec<TermCell>> {
        let recycled = if self.scrollback.len() >= MAX_SCROLLBACK {
            self.scrollback.pop_front()
        } else {
            None
        };
        self.scrollback.push_back(line);
        recycled
    }

    fn scroll_up_region(&mut self, n: usize) {
        let count = n.min(self.scroll_bottom - self.scroll_top + 1);
        let blank = self.attrs.blank_cell();
        let save_scrollback = self.scroll_top == 0
            && self.scroll_bottom == self.rows - 1
            && self.alt_backup.is_none();
        for _ in 0..count {
            let mut evicted = self.grid.remove(self.scroll_top);
            let next_row = if save_scrollback {
                if let Some(mut recycled) = self.push_scrollback_recycle(evicted) {
                    recycled.resize(self.cols, blank);
                    recycled.fill(blank);
                    recycled
                } else {
                    vec![blank; self.cols]
                }
            } else {
                evicted.resize(self.cols, blank);
                evicted.fill(blank);
                evicted
            };
            self.grid.insert(self.scroll_bottom, next_row);
        }
    }

    fn scroll_down_region(&mut self, n: usize) {
        let count = n.min(self.scroll_bottom - self.scroll_top + 1);
        let blank = self.attrs.blank_cell();
        for _ in 0..count {
            let mut evicted = self.grid.remove(self.scroll_bottom);
            evicted.resize(self.cols, blank);
            evicted.fill(blank);
            self.grid.insert(self.scroll_top, evicted);
        }
    }

    fn insert_lines(&mut self, n: usize) {
        if self.cursor_row < self.scroll_top || self.cursor_row > self.scroll_bottom {
            return;
        }
        let count = n.min(self.scroll_bottom - self.cursor_row + 1);
        let blank = self.attrs.blank_cell();
        for _ in 0..count {
            let mut evicted = self.grid.remove(self.scroll_bottom);
            evicted.resize(self.cols, blank);
            evicted.fill(blank);
            self.grid.insert(self.cursor_row, evicted);
        }
    }

    fn delete_lines(&mut self, n: usize) {
        if self.cursor_row < self.scroll_top || self.cursor_row > self.scroll_bottom {
            return;
        }
        let count = n.min(self.scroll_bottom - self.cursor_row + 1);
        let blank = self.attrs.blank_cell();
        for _ in 0..count {
            let mut evicted = self.grid.remove(self.cursor_row);
            evicted.resize(self.cols, blank);
            evicted.fill(blank);
            self.grid.insert(self.scroll_bottom, evicted);
        }
    }

    fn insert_chars(&mut self, n: usize) {
        let row = &mut self.grid[self.cursor_row];
        let count = n.min(self.cols - self.cursor_col);
        if count == 0 {
            return;
        }
        let blank = self.attrs.blank_cell();
        row.copy_within(
            self.cursor_col..(self.cols - count),
            self.cursor_col + count,
        );
        row[self.cursor_col..(self.cursor_col + count)].fill(blank);
    }

    fn delete_chars(&mut self, n: usize) {
        let row = &mut self.grid[self.cursor_row];
        let count = n.min(self.cols - self.cursor_col);
        if count == 0 {
            return;
        }
        let blank = self.attrs.blank_cell();
        row.copy_within((self.cursor_col + count)..self.cols, self.cursor_col);
        row[(self.cols - count)..self.cols].fill(blank);
    }

    fn erase_in_display(&mut self, mode: usize) {
        let blank = self.attrs.blank_cell();
        match mode {
            0 => {
                self.grid[self.cursor_row][self.cursor_col..].fill(blank);
                for r in (self.cursor_row + 1)..self.rows {
                    self.grid[r].fill(blank);
                }
            }
            1 => {
                for r in 0..self.cursor_row {
                    self.grid[r].fill(blank);
                }
                let end = (self.cursor_col + 1).min(self.cols);
                self.grid[self.cursor_row][..end].fill(blank);
            }
            2 | 3 => {
                for r in &mut self.grid {
                    r.fill(blank);
                }
                if mode == 3 {
                    self.scrollback.clear();
                    self.scroll_offset = 0;
                }
            }
            _ => {}
        }
    }

    fn erase_in_line(&mut self, mode: usize) {
        let blank = self.attrs.blank_cell();
        match mode {
            0 => self.grid[self.cursor_row][self.cursor_col..].fill(blank),
            1 => {
                let end = (self.cursor_col + 1).min(self.cols);
                self.grid[self.cursor_row][..end].fill(blank);
            }
            2 => self.grid[self.cursor_row].fill(blank),
            _ => {}
        }
    }

    /// Converts visible terminal rows (honoring `scroll_offset` and active cursor cell) into
    /// styled [`RichText`] rows ready for zero-misalignment Parley rendering.
    #[must_use]
    pub fn render_rich_rows(&self, palette: &TermPalette, focused: bool) -> Vec<RichText> {
        let sb_len = self.scrollback.len();
        let off = self.scroll_offset.min(sb_len);
        let total = sb_len + self.rows;
        let start = total.saturating_sub(self.rows + off);
        let show_cursor = off == 0 && self.cursor_visible;

        let mut out = Vec::with_capacity(self.rows);
        for vis_row in 0..self.rows {
            let abs = start + vis_row;
            let cells: &[TermCell] = if abs < sb_len {
                self.scrollback[abs].as_slice()
            } else {
                let g_idx = abs - sb_len;
                self.grid.get(g_idx).map_or(&[], Vec::as_slice)
            };
            let cursor_col = (show_cursor && vis_row == self.cursor_row).then_some(self.cursor_col);
            out.push(cells_to_rich_line(cells, palette, cursor_col, focused));
        }
        out
    }

    /// Extracts plain visible terminal lines (trimmed trailing spaces) for clipboard copy or tests.
    #[must_use]
    pub fn visible_plain_text(&self) -> String {
        let sb_len = self.scrollback.len();
        let off = self.scroll_offset.min(sb_len);
        let total = sb_len + self.rows;
        let start = total.saturating_sub(self.rows + off);
        let mut lines = Vec::with_capacity(self.rows);
        for vis_row in 0..self.rows {
            let abs = start + vis_row;
            let cells: &[TermCell] = if abs < sb_len {
                self.scrollback[abs].as_slice()
            } else {
                self.grid.get(abs - sb_len).map_or(&[], Vec::as_slice)
            };
            let s: String = cells.iter().map(|c| c.ch).collect();
            lines.push(s.trim_end().to_owned());
        }
        while lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        lines.join("\n")
    }
}

const MAX_CSI_PARAMS: usize = 16;

fn parse_csi_params(slice: &[u8]) -> ([usize; MAX_CSI_PARAMS], usize) {
    let mut out = [0_usize; MAX_CSI_PARAMS];
    if slice.is_empty() {
        return (out, 0);
    }
    let mut len = 0_usize;
    let mut cur: usize = 0;
    let mut has_digit = false;
    for &b in slice {
        if b.is_ascii_digit() {
            cur = cur.saturating_mul(10).saturating_add(usize::from(b - b'0'));
            has_digit = true;
        } else if b == b';' || b == b':' {
            if len < MAX_CSI_PARAMS {
                out[len] = if has_digit { cur } else { 0 };
                len += 1;
            }
            cur = 0;
            has_digit = false;
        }
    }
    if len < MAX_CSI_PARAMS {
        out[len] = if has_digit { cur } else { 0 };
        len += 1;
    }
    (out, len)
}

fn parse_extended_color(rest: &[usize]) -> Option<(TermColor, usize)> {
    match rest.first().copied() {
        Some(5) if rest.len() >= 2 => Some((TermColor::Indexed(rest[1].min(255) as u8), 2)),
        Some(2) if rest.len() >= 4 => Some((
            TermColor::Rgb(
                rest[1].min(255) as u8,
                rest[2].min(255) as u8,
                rest[3].min(255) as u8,
            ),
            4,
        )),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq)]
struct RunStyle {
    fg: Option<Color>,
    bg: Option<Color>,
    bold: bool,
    italic: bool,
    underline: bool,
    strikethrough: bool,
}

fn cells_to_rich_line(
    cells: &[TermCell],
    palette: &TermPalette,
    cursor_col: Option<usize>,
    focused: bool,
) -> RichText {
    // Trim trailing default-background spaces while keeping cursor column intact.
    let mut last_non_blank = 0;
    for (idx, cell) in cells.iter().enumerate() {
        let has_bg = cell.bg != TermColor::DefaultBg || (cell.flags & CELL_INVERSE) != 0;
        let has_deco = (cell.flags & (CELL_UNDERLINE | CELL_STRIKETHROUGH)) != 0;
        if cell.ch != ' ' || has_bg || has_deco {
            last_non_blank = idx + 1;
        }
    }
    let end_col = cursor_col.map_or(last_non_blank, |c| last_non_blank.max(c + 1));
    if end_col == 0 {
        return RichText::plain(String::from(" "));
    }

    let mut text = String::with_capacity(end_col);
    let mut spans: Vec<RichSpan> = Vec::new();
    let mut cur_style: Option<RunStyle> = None;
    let mut run_start = 0_usize;

    let flush = |spans: &mut Vec<RichSpan>, style: RunStyle, start: usize, end: usize| {
        if start >= end {
            return;
        }
        let is_plain = style.fg.is_none()
            && style.bg.is_none()
            && !style.bold
            && !style.italic
            && !style.underline
            && !style.strikethrough;
        if is_plain {
            return;
        }
        let mut sp = RichSpan::new(start..end);
        sp.set_color(style.fg);
        sp.set_bg_color(style.bg);
        if style.bold {
            sp.set_weight(Some(700));
        }
        if style.italic {
            sp.set_italic(true);
        }
        if style.underline {
            sp.set_underline(true);
        }
        if style.strikethrough {
            sp.set_strikethrough(true);
        }
        spans.push(sp);
    };

    for col in 0..end_col {
        let cell = cells.get(col).copied().unwrap_or_default();
        let is_cursor = cursor_col == Some(col);
        let style = if is_cursor {
            if focused {
                RunStyle {
                    fg: Some(palette.cursor_fg),
                    bg: Some(palette.cursor_bg),
                    bold: (cell.flags & CELL_BOLD) != 0,
                    italic: false,
                    underline: false,
                    strikethrough: false,
                }
            } else {
                RunStyle {
                    fg: Some(palette.default_fg),
                    bg: Some(palette.cursor_bg.with_alpha(0.32)),
                    bold: false,
                    italic: false,
                    underline: false,
                    strikethrough: false,
                }
            }
        } else {
            let inverse = (cell.flags & CELL_INVERSE) != 0;
            let mut fg = if inverse {
                palette
                    .resolve(cell.bg, false)
                    .unwrap_or(palette.default_bg)
            } else {
                palette.resolve(cell.fg, true).unwrap_or(palette.default_fg)
            };
            let bg = if inverse {
                Some(palette.resolve(cell.fg, true).unwrap_or(palette.default_fg))
            } else if cell.bg == TermColor::DefaultBg {
                None
            } else {
                palette.resolve(cell.bg, false)
            };
            if (cell.flags & CELL_DIM) != 0 {
                fg = fg.with_alpha(0.62);
            }
            let fg_opt = (fg != palette.default_fg).then_some(fg);
            RunStyle {
                fg: fg_opt,
                bg,
                bold: (cell.flags & CELL_BOLD) != 0,
                italic: (cell.flags & CELL_ITALIC) != 0,
                underline: (cell.flags & CELL_UNDERLINE) != 0,
                strikethrough: (cell.flags & CELL_STRIKETHROUGH) != 0,
            }
        };

        let byte_pos = text.len();
        if let Some(prev) = cur_style {
            if prev != style {
                flush(&mut spans, prev, run_start, byte_pos);
                cur_style = Some(style);
                run_start = byte_pos;
            }
        } else {
            cur_style = Some(style);
            run_start = byte_pos;
        }
        text.push(if cell.ch == '\0' { ' ' } else { cell.ch });
    }
    if let Some(last) = cur_style {
        flush(&mut spans, last, run_start, text.len());
    }

    let mut rt = RichText::plain(text);
    rt.spans = spans;
    rt
}
