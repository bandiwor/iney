//! Reconstructs Sass-style indentation and original spacing from a `proc_macro::TokenStream`
//! using stable `Span::start()` / `Span::end()` (`LineColumn`) coordinates.

use std::num::NonZeroUsize;

use proc_macro::{Delimiter, Spacing, Span, TokenStream, TokenTree};

/// Reconstructed DSL source text plus a line-to-`Span` map for precise `rustc` diagnostics.
pub struct ReconstructedSource {
    pub text: String,
    pub base_line: usize,
    pub line_spans: Vec<(usize, Span)>,
}

impl ReconstructedSource {
    /// Looks up the best Rust `Span` corresponding to a 1-based line inside `self.text`.
    pub fn span_for_dsl_line(&self, dsl_line: usize) -> Span {
        self.line_spans
            .iter()
            .find(|(line, _)| *line == dsl_line)
            .or_else(|| self.line_spans.last())
            .map_or_else(Span::call_site, |(_, s)| *s)
    }
}

/// Converts an inline `ui! { ... }` token stream back into exact line-and-column formatted DSL text.
pub fn reconstruct_from_tokens(stream: TokenStream) -> ReconstructedSource {
    let mut state = ReconstructState::default();
    state.emit_stream(stream);
    ReconstructedSource {
        text: state.out,
        base_line: state.base_line.map_or(1, NonZeroUsize::get),
        line_spans: state.line_spans,
    }
}

#[derive(Default)]
struct ReconstructState {
    out: String,
    /// 1-based starting line (`Span::start().line() >= 1`), `8 B` vs `16 B`.
    base_line: Option<NonZeroUsize>,
    cur_line: usize,
    cur_col: usize,
    prev_joint: bool,
    line_spans: Vec<(usize, Span)>,
}

const _: () = {
    assert!(size_of::<Option<NonZeroUsize>>() == size_of::<usize>());
};

impl ReconstructState {
    fn emit_stream(&mut self, stream: TokenStream) {
        for tt in stream {
            match tt {
                TokenTree::Group(group) => {
                    let (open_ch, close_ch) = match group.delimiter() {
                        Delimiter::Parenthesis => (Some('('), Some(')')),
                        Delimiter::Bracket => (Some('['), Some(']')),
                        Delimiter::Brace => (Some('{'), Some('}')),
                        Delimiter::None => (None, None),
                    };
                    if let Some(ch) = open_ch {
                        self.advance_to(group.span_open(), false);
                        self.out.push(ch);
                        self.cur_col += 1;
                        self.prev_joint = false;
                    }
                    self.emit_stream(group.stream());
                    if let Some(ch) = close_ch {
                        self.advance_to(group.span_close(), true);
                        self.out.push(ch);
                        self.cur_col += 1;
                        self.prev_joint = false;
                    }
                }
                TokenTree::Ident(ident) => {
                    let s = ident.to_string();
                    self.advance_to(ident.span(), false);
                    let end = ident.span().end();
                    self.out.push_str(&s);
                    self.update_cursor_after(end, s.chars().count());
                    self.prev_joint = false;
                }
                TokenTree::Literal(lit) => {
                    let s = lit.to_string();
                    self.advance_to(lit.span(), false);
                    let end = lit.span().end();
                    self.out.push_str(&s);
                    self.update_cursor_after(end, s.chars().count());
                    self.prev_joint = false;
                }
                TokenTree::Punct(punct) => {
                    let ch = punct.as_char();
                    let is_tight_after = matches!(ch, ',' | ';' | '.' | ':' | '%');
                    self.advance_to(punct.span(), is_tight_after);
                    let end = punct.span().end();
                    self.out.push(ch);
                    self.update_cursor_after(end, 1);
                    self.prev_joint = punct.spacing() == Spacing::Joint;
                }
            }
        }
    }

    fn advance_to(&mut self, span: Span, tight_close: bool) {
        let start = span.start();
        let tok_line = start.line();
        let tok_col = start.column().saturating_sub(1);

        if self.base_line.is_none() {
            self.base_line = NonZeroUsize::new(tok_line.max(1));
            self.cur_line = tok_line;
            self.cur_col = 0;
            // Preserve exact leading indentation of the very first line!
            for _ in 0..tok_col {
                self.out.push(' ');
            }
            self.cur_col = tok_col;
            self.record_line_span(tok_line, span);
            return;
        }

        if tok_line > self.cur_line {
            let newlines = tok_line - self.cur_line;
            for _ in 0..newlines {
                self.out.push('\n');
            }
            for _ in 0..tok_col {
                self.out.push(' ');
            }
            self.cur_line = tok_line;
            self.cur_col = tok_col;
            self.record_line_span(tok_line, span);
        } else if tok_line == self.cur_line {
            if tok_col > self.cur_col {
                let spaces = tok_col - self.cur_col;
                for _ in 0..spaces {
                    self.out.push(' ');
                }
                self.cur_col = tok_col;
            } else if tok_col < self.cur_col && !self.prev_joint && !tight_close {
                // Synthetic/macro-generated fallback: avoid accidentally fusing distinct tokens.
                if let Some(last) = self.out.chars().last()
                    && !matches!(
                        last,
                        ' ' | '\n' | '(' | '[' | '{' | '.' | '@' | '#' | ':' | '$'
                    )
                {
                    self.out.push(' ');
                    self.cur_col += 1;
                }
            }
        }
    }

    fn update_cursor_after(&mut self, end: Span, fallback_chars: usize) {
        let end_line = end.line();
        let end_col = end.column().saturating_sub(1);
        if end_line > self.cur_line {
            self.cur_line = end_line;
            self.cur_col = end_col;
        } else if end_line == self.cur_line && end_col >= self.cur_col {
            self.cur_col = end_col;
        } else {
            self.cur_col += fallback_chars;
        }
    }

    fn record_line_span(&mut self, src_line: usize, span: Span) {
        let base = self.base_line.map_or(src_line, NonZeroUsize::get);
        let dsl_line = src_line.saturating_sub(base) + 1;
        if self.line_spans.last().is_none_or(|(l, _)| *l != dsl_line) {
            self.line_spans.push((dsl_line, span));
        }
    }
}
