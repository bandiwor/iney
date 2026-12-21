//! Extensible editing plugin hook ([`CodeEditorPlugin`]) and built-in [`AutoClosePairsPlugin`]
//! for smart bracket & string quote auto-closing, selection wrapping, closing-delimiter skip-over,
//! smart Enter expansion (`{|}`), and paired Backspace deletion.

use iney_text::{CodeDocument, SyntaxLanguage};

/// Outcome returned by a [`CodeEditorPlugin`] hook when handling a keyboard editing event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginAction {
    /// Plugin did not intercept the event; continue to the next plugin or default editor behavior.
    Pass,
    /// Plugin mutated document text (triggers incremental line refresh, dirty state, and search sync).
    MutatedText,
    /// Plugin moved cursors/selections only without mutating text (zero line rebuilds).
    MovedCursor,
}

/// Pluggable editing hook attached to [`super::CodeEditorState`] for language-aware typing helpers
/// (auto-closing pairs, smart Enter, paired Backspace, snippets, or custom IDE extensions).
pub trait CodeEditorPlugin {
    /// Stable identifier used for inspection and dynamic removal (`state.remove_plugin(id)`).
    fn id(&self) -> &'static str;

    /// Runs before default single-character keyboard typing (not invoked for multi-char pastes).
    fn on_char_input(
        &self,
        _doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _ch: char,
        _tab_spaces: usize,
    ) -> PluginAction {
        PluginAction::Pass
    }

    /// Runs before default `Enter` auto-indent handling.
    fn on_enter(
        &self,
        _doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _tab_spaces: usize,
    ) -> PluginAction {
        PluginAction::Pass
    }

    /// Runs before default plain `Backspace` handling (not invoked for `Ctrl+Backspace`).
    fn on_backspace(
        &self,
        _doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _tab_spaces: usize,
    ) -> PluginAction {
        PluginAction::Pass
    }
}

const BRACKET_PAIRS: &[(char, char)] = &[('(', ')'), ('[', ']'), ('{', '}')];
const ALL_DELETE_PAIRS: &[(char, char)] = &[
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
];

/// Built-in **Auto-Close Brackets & Strings** plugin (`()`, `[]`, `{}`, `""`, `''`, and backticks).
///
/// Features:
/// - Auto-closes opening brackets & language-appropriate string quotes (skipping `'` in Rust so
///   lifetimes like `'a` / `'static` never get unwanted closing quotes, while keeping `'` active
///   in C/H for `'a'` / `'\0'` char literals);
/// - Wraps active single- and multi-cursor selections cleanly when typing an opener or quote;
/// - Overtypes (skips over) balanced closing brackets (`)`, `]`, `}`) and closing quotes;
/// - Expands `Enter` inside `{|}`, `[|]`, `(|)` into an indented inner line plus aligned closer;
/// - Deletes empty matching pairs together on `Backspace` in one atomic Undo step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct AutoClosePairsPlugin {
    pub brackets: bool,
    pub quotes: bool,
    pub smart_enter: bool,
    pub paired_backspace: bool,
    pub skip_closing: bool,
}

impl Default for AutoClosePairsPlugin {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoClosePairsPlugin {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            brackets: true,
            quotes: true,
            smart_enter: true,
            paired_backspace: true,
            skip_closing: true,
        }
    }

    #[must_use]
    pub const fn with_brackets(mut self, enabled: bool) -> Self {
        self.brackets = enabled;
        self
    }

    #[must_use]
    pub const fn with_quotes(mut self, enabled: bool) -> Self {
        self.quotes = enabled;
        self
    }
}

impl CodeEditorPlugin for AutoClosePairsPlugin {
    fn id(&self) -> &'static str {
        "auto-close-pairs"
    }

    fn on_char_input(
        &self,
        doc: &mut CodeDocument,
        lang: SyntaxLanguage,
        ch: char,
        _tab_spaces: usize,
    ) -> PluginAction {
        let has_selection = doc.cursors().iter().any(|c| !c.is_collapsed());

        // 1. Wrapping an active selection works for any enabled bracket or quote opener.
        if has_selection {
            let wrap_close = match ch {
                '(' if self.brackets => Some(')'),
                '[' if self.brackets => Some(']'),
                '{' if self.brackets => Some('}'),
                '"' | '\'' | '`' if self.quotes => Some(ch),
                _ => None,
            };
            if let Some(close) = wrap_close {
                doc.insert_pair_all(ch, close);
                return PluginAction::MutatedText;
            }
            return PluginAction::Pass;
        }

        // 2. Quotes (`"`, `'`, `` ` ``): skip-over existing closer OR smart-open new pair.
        if self.quotes && matches!(ch, '"' | '\'' | '`') {
            if self.skip_closing && can_skip_over_quote(doc, ch) && doc.skip_over_char_all(ch) {
                return PluginAction::MovedCursor;
            }
            if quote_auto_close_allowed_for_lang(lang, ch) && can_auto_close_quote(doc, ch) {
                doc.insert_pair_all(ch, ch);
                return PluginAction::MutatedText;
            }
            return PluginAction::Pass;
        }

        // 3. Opening brackets (`(`, `[`, `{`): auto-close before whitespace/EOL/delimiters.
        if self.brackets
            && let Some(close) = matching_bracket_close(ch)
        {
            if can_auto_close_bracket(doc) {
                doc.insert_pair_all(ch, close);
                return PluginAction::MutatedText;
            }
            return PluginAction::Pass;
        }

        // 4. Closing brackets (`)`, `]`, `}`): skip over existing balanced closer cleanly.
        if self.brackets
            && self.skip_closing
            && let Some(open) = matching_bracket_open(ch)
            && can_skip_over_closing_bracket(doc, open, ch)
            && doc.skip_over_char_all(ch)
        {
            return PluginAction::MovedCursor;
        }

        PluginAction::Pass
    }

    fn on_enter(
        &self,
        doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        tab_spaces: usize,
    ) -> PluginAction {
        if self.smart_enter && doc.expand_bracket_newline_all(BRACKET_PAIRS, tab_spaces) {
            PluginAction::MutatedText
        } else {
            PluginAction::Pass
        }
    }

    fn on_backspace(
        &self,
        doc: &mut CodeDocument,
        _lang: SyntaxLanguage,
        _tab_spaces: usize,
    ) -> PluginAction {
        if self.paired_backspace && doc.delete_surrounding_pair_all(ALL_DELETE_PAIRS) {
            PluginAction::MutatedText
        } else {
            PluginAction::Pass
        }
    }
}

const fn matching_bracket_close(open: char) -> Option<char> {
    match open {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        _ => None,
    }
}

const fn matching_bracket_open(close: char) -> Option<char> {
    match close {
        ')' => Some('('),
        ']' => Some('['),
        '}' => Some('{'),
        _ => None,
    }
}

const fn quote_auto_close_allowed_for_lang(lang: SyntaxLanguage, quote: char) -> bool {
    match quote {
        '"' => true,
        // Skip `'` auto-close in Rust so lifetimes (`'a`, `'static`) never fight the user,
        // and in JSON/Iney where single quotes are not string delimiters.
        '\'' => matches!(
            lang,
            SyntaxLanguage::C | SyntaxLanguage::Toml | SyntaxLanguage::Plain
        ),
        '`' => matches!(lang, SyntaxLanguage::Plain),
        _ => false,
    }
}

fn is_escaped_at(text: &str, byte_pos: usize) -> bool {
    let bytes = text.as_bytes();
    let mut i = byte_pos.min(bytes.len());
    let mut slashes = 0_usize;
    while i > 0 && bytes[i - 1] == b'\\' {
        slashes += 1;
        i -= 1;
    }
    slashes % 2 == 1
}

fn allows_auto_close_before(next: Option<char>) -> bool {
    match next {
        None => true,
        Some(ch) => {
            ch.is_whitespace() || matches!(ch, ')' | ']' | '}' | ',' | ';' | ':' | '.' | '!' | '?')
        }
    }
}

fn can_auto_close_bracket(doc: &CodeDocument) -> bool {
    let text = doc.text();
    !doc.cursors().is_empty()
        && doc.cursors().iter().all(|c| {
            let pos = c.head;
            !is_escaped_at(text, pos) && allows_auto_close_before(text[pos..].chars().next())
        })
}

fn can_skip_over_quote(doc: &CodeDocument, quote: char) -> bool {
    let text = doc.text();
    !doc.cursors().is_empty()
        && doc
            .cursors()
            .iter()
            .all(|c| text[c.head..].starts_with(quote) && !is_escaped_at(text, c.head))
}

fn can_auto_close_quote(doc: &CodeDocument, quote: char) -> bool {
    let text = doc.text();
    if doc.cursors().is_empty() {
        return false;
    }
    for c in doc.cursors() {
        let pos = c.head;
        if is_escaped_at(text, pos) {
            return false;
        }
        let prev = text[..pos].chars().next_back();
        if prev.is_some_and(|p| p.is_alphanumeric() || p == '_' || p == quote) {
            return false;
        }
        let next = text[pos..].chars().next();
        if !allows_auto_close_before(next) || next == Some(quote) {
            return false;
        }
        // Only open a new quote pair if unescaped quotes of this kind before cursor on the line
        // are even (if odd, the user is closing an already-open string).
        let line = doc.byte_to_line_col(pos).0;
        let line_start = doc.line_range(line).map_or(0, |r| r.start);
        let prefix = &text[line_start..pos];
        let mut count = 0_usize;
        let mut escaped = false;
        for ch in prefix.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == quote {
                count += 1;
            }
        }
        if count % 2 == 1 {
            return false;
        }
    }
    true
}

fn can_skip_over_closing_bracket(doc: &CodeDocument, open: char, close: char) -> bool {
    let text = doc.text();
    if doc.cursors().is_empty() {
        return false;
    }
    for c in doc.cursors() {
        let pos = c.head;
        if !text[pos..].starts_with(close) || is_escaped_at(text, pos) {
            return false;
        }
        // Skip over only when this bracket kind is already balanced or over-closed on the line
        // (so typing `)` in `foo(bar(x|)` inserts the missing `)` instead of skipping!).
        let line = doc.byte_to_line_col(pos).0;
        let line_str = doc.line_str(line).unwrap_or("");
        let mut opens = 0_usize;
        let mut closes = 0_usize;
        let mut in_quote: Option<char> = None;
        let mut escaped = false;
        for ch in line_str.chars() {
            if let Some(q) = in_quote {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    in_quote = None;
                }
                continue;
            }
            if ch == '"' || ch == '\'' {
                in_quote = Some(ch);
            } else if ch == open {
                opens += 1;
            } else if ch == close {
                closes += 1;
            }
        }
        if opens > closes {
            return false;
        }
    }
    true
}
