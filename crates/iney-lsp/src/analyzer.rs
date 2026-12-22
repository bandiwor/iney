//! Structural `.iney` document analyzer: AST-light element/binding extraction,
//! diagnostics with quick-fixes, folding ranges, and cursor-context classification.

use std::collections::{BTreeMap, HashSet};

use crate::catalog::{
    BARE_FLAGS, COMMON_PROPS, ICONS, SHORT_EVENTS, TAGS, THEME_TOKENS, find_closest, find_event,
    find_icon, find_prop, find_tag, find_theme_token, is_valid_flag_for_tag,
};
use crate::lexer::{Token, TokenKind, lex, parse_hex_color};
use crate::protocol::{LineIndex, Range};
use crate::workspace::{ComponentParam, WorkspaceIndex, parse_param_list};

/// Severity levels matching LSP `DiagnosticSeverity`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error = 1,
    Warning = 2,
    Information = 3,
    Hint = 4,
}

/// Optional quick-fix replacement attached to a diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickFix {
    pub title: String,
    pub replacement: String,
}

/// Diagnostic produced by the `.iney` analyzer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub start: usize,
    pub end: usize,
    pub severity: Severity,
    pub message: String,
    pub quick_fix: Option<QuickFix>,
}

/// Legacy line/col diagnostic representation kept for `iney-cli` compatibility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IneyDiagnostic {
    pub line: u32,
    pub col_start: u32,
    pub col_end: u32,
    pub severity: u8,
    pub message: String,
}

/// Kind of local variable binding in `.iney`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalBindingKind {
    State,
    Signal,
    Computed,
    Memo,
    Let,
    ForVar,
    ParamSignal,
    ParamReadSignal,
    ParamCallback,
    Param,
}

impl LocalBindingKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::State => "state (Signal)",
            Self::Signal => "signal (Signal)",
            Self::Computed => "computed (Fn)",
            Self::Memo => "memo (Memo)",
            Self::Let => "let",
            Self::ForVar => "loop item",
            Self::ParamSignal => "param Signal",
            Self::ParamReadSignal => "param ReadSignal/Memo",
            Self::ParamCallback => "param Fn",
            Self::Param => "param",
        }
    }

    pub const fn inlay_label(self) -> Option<&'static str> {
        match self {
            Self::State | Self::Signal => Some(": Signal"),
            Self::Computed => Some(": Computed"),
            Self::Memo => Some(": Memo"),
            _ => None,
        }
    }
}

/// Local binding declaration inside a `.iney` file.
#[derive(Debug, Clone)]
pub struct LocalBinding {
    pub name: String,
    pub kind: LocalBindingKind,
    pub ty: Option<String>,
    pub name_start: usize,
    pub name_end: usize,
    pub decl_line: u32,
    pub scope_start_line: u32,
    pub scope_end_line: u32,
}

/// Component declared inside this `.iney` file.
#[derive(Debug, Clone)]
pub struct LocalComponent {
    pub name: String,
    pub vis: String,
    pub params: Vec<ComponentParam>,
    pub name_start: usize,
    pub name_end: usize,
    pub start_line: u32,
    pub end_line: u32,
    pub header_end_offset: usize,
}

/// Parsed argument inside an element call `tag(...)`.
#[derive(Debug, Clone)]
pub enum CallArgKind {
    NamedProp {
        name: String,
        name_start: usize,
        name_end: usize,
        eq_offset: usize,
        val_start: usize,
        val_end: usize,
        is_reactive: bool,
    },
    ShortEvent {
        name: String,
        at_start: usize,
        name_end: usize,
        params: Vec<(String, usize, usize)>,
        eq_offset: usize,
        val_start: usize,
        val_end: usize,
    },
    Positional {
        start: usize,
        end: usize,
        is_reactive: bool,
        bare_ident: Option<String>,
    },
}

/// Single parsed element call `tag(...)` (or bare `tag`).
#[derive(Debug, Clone)]
pub struct ElementCall {
    pub tag: String,
    pub tag_start: usize,
    pub tag_end: usize,
    pub line: u32,
    pub indent: usize,
    pub open_paren: Option<usize>,
    pub close_paren: Option<usize>,
    pub args: Vec<CallArgKind>,
    pub end_line: u32,
}

/// Reference to an i18n key inside `@t("key")` or `t("key")`.
#[derive(Debug, Clone)]
pub struct I18nRef {
    pub key: String,
    pub quote_start: usize,
    pub key_start: usize,
    pub key_end: usize,
    pub call_end: usize,
    pub line: u32,
}

/// Reference to a `#hex` color literal.
#[derive(Debug, Clone)]
pub struct ColorRef {
    pub start: usize,
    pub end: usize,
    pub rgba: (f64, f64, f64, f64),
}

/// Complete analyzed representation of a `.iney` document.
#[derive(Debug, Clone)]
pub struct DocumentAnalysis {
    pub lines: LineIndex,
    pub tokens: Vec<Token>,
    pub components: Vec<LocalComponent>,
    pub bindings: Vec<LocalBinding>,
    pub elements: Vec<ElementCall>,
    pub i18n_refs: Vec<I18nRef>,
    pub colors: Vec<ColorRef>,
    pub diagnostics: Vec<Diagnostic>,
    pub folding_ranges: Vec<(u32, u32)>,
}

/// Context at a specific cursor offset (used by completion & signature help).
#[derive(Debug, Clone)]
pub enum CursorContext {
    InsideI18nString {
        prefix: String,
        replace_start: usize,
        replace_end: usize,
    },
    ThemeToken {
        prefix: String,
        dollar_start: usize,
        replace_end: usize,
    },
    IconPath {
        prefix: String,
        replace_start: usize,
        replace_end: usize,
    },
    AtTrigger {
        prefix: String,
        at_start: usize,
        replace_end: usize,
        in_element_tag: Option<String>,
        at_statement_start: bool,
    },
    PropValue {
        tag: String,
        prop: String,
        prefix: String,
        replace_start: usize,
        replace_end: usize,
    },
    ElementFirstIconArg {
        tag: String,
        prefix: String,
        replace_start: usize,
        replace_end: usize,
    },
    ElementPropOrFlag {
        tag: String,
        prefix: String,
        used_props: HashSet<String>,
        replace_start: usize,
        replace_end: usize,
    },
    StatementStart {
        prefix: String,
        replace_start: usize,
        replace_end: usize,
    },
    Expression {
        prefix: String,
        replace_start: usize,
        replace_end: usize,
    },
}

/// Analyzes a `.iney` document with optional workspace component & i18n context.
pub fn analyze_document(src: &str, workspace: Option<&WorkspaceIndex>) -> DocumentAnalysis {
    let lines = LineIndex::new(src);
    let tokens = lex(src);
    let mut diagnostics = Vec::new();
    let mut components = Vec::new();
    let mut bindings = Vec::new();
    let mut elements = Vec::new();
    let mut i18n_refs = Vec::new();
    let mut colors = Vec::new();

    // 1. Lexical diagnostics & color extraction + balanced delimiters check.
    check_lex_and_delimiters(src, &tokens, &mut colors, &mut diagnostics);

    // 2. Scan `@t("...")` and `t("...")` i18n references everywhere in the token stream.
    collect_i18n_refs(src, &tokens, &mut i18n_refs);

    // 3. Validate all `$theme` tokens everywhere.
    validate_theme_tokens(src, &tokens, &mut diagnostics);

    // 4. Parse line-by-line structural headers (components, bindings, elements, statements).
    parse_structure(
        src,
        &lines,
        &tokens,
        workspace,
        &mut components,
        &mut bindings,
        &mut elements,
        &mut diagnostics,
    );

    // 5. Validate i18n references against loaded locale catalog (if non-empty).
    if let Some(ws) = workspace
        && !ws.locales.is_empty()
    {
        for r in &i18n_refs {
            if !ws.locales.translations.contains_key(&r.key) {
                let suggestion =
                    find_closest(&r.key, ws.locales.translations.keys().map(String::as_str));
                let (msg, quick_fix) = if let Some(best) = suggestion {
                    (
                        format!(
                            "missing i18n translation key '{}' (did you mean '{best}'?)",
                            r.key
                        ),
                        Some(QuickFix {
                            title: format!("Replace with '{best}'"),
                            replacement: best.to_owned(),
                        }),
                    )
                } else {
                    (format!("missing i18n translation key '{}'", r.key), None)
                };
                diagnostics.push(Diagnostic {
                    start: r.key_start,
                    end: r.key_end,
                    severity: Severity::Error,
                    message: msg,
                    quick_fix,
                });
            }
        }
    }

    // 6. Compute folding ranges from indentation & multi-line parens.
    let folding_ranges = compute_folding_ranges(src, &lines, &elements);

    DocumentAnalysis {
        lines,
        tokens,
        components,
        bindings,
        elements,
        i18n_refs,
        colors,
        diagnostics,
        folding_ranges,
    }
}

/// Compatibility helper matching the legacy `iney_cli::lsp::analyze_iney_document` API.
pub fn analyze_iney_document(
    source: &str,
    known_i18n_keys: Option<&BTreeMap<String, String>>,
) -> Vec<IneyDiagnostic> {
    let ws = known_i18n_keys.map(|keys| {
        let mut idx = WorkspaceIndex::default();
        for (k, v) in keys {
            idx.locales
                .translations
                .insert(k.clone(), vec![(String::from("default"), v.clone())]);
        }
        idx
    });
    let analysis = analyze_document(source, ws.as_ref());
    analysis
        .diagnostics
        .into_iter()
        .map(|d| {
            let range = analysis.lines.span_to_range(source, d.start, d.end);
            IneyDiagnostic {
                line: range.start.line,
                col_start: range.start.character,
                col_end: range.end.character,
                severity: d.severity as u8,
                message: d.message,
            }
        })
        .collect()
}

impl DocumentAnalysis {
    /// Returns visible local bindings in scope at `line`.
    pub fn bindings_at_line(&self, line: u32) -> Vec<&LocalBinding> {
        self.bindings
            .iter()
            .filter(|b| line >= b.scope_start_line && line <= b.scope_end_line)
            .collect()
    }

    /// Finds the innermost `ElementCall` whose `(...)` parameter list contains `offset`.
    pub fn enclosing_element_call(&self, offset: usize) -> Option<&ElementCall> {
        self.elements
            .iter()
            .filter(|e| {
                if let Some(open) = e.open_paren {
                    let close = e.close_paren.unwrap_or(usize::MAX);
                    offset > open && offset <= close
                } else {
                    false
                }
            })
            .min_by_key(|e| {
                e.close_paren
                    .unwrap_or(usize::MAX)
                    .saturating_sub(e.open_paren.unwrap_or(0))
            })
    }

    /// Classifies the cursor context at byte `offset` for intelligent completion.
    pub fn cursor_context(&self, src: &str, offset: usize) -> CursorContext {
        let clamped = offset.min(src.len());
        let pos = self.lines.offset_to_position(src, clamped);
        let line_start = self.lines.line_start_offset(pos.line);
        let before_cursor_on_line = &src[line_start..clamped];

        // 1. Inside `@t("...")` or `t("...")` string literal?
        if let Some(ctx) = detect_i18n_string_context(src, clamped) {
            return ctx;
        }

        // 2. Typing `$theme` token?
        if let Some((dollar_start, prefix)) = scan_back_prefixed(src, clamped, b'$') {
            return CursorContext::ThemeToken {
                prefix: prefix.to_owned(),
                dollar_start,
                replace_end: clamped,
            };
        }

        // 3. Typing `Icon::...`?
        let (icon_word_start, icon_word) = scan_back_ident(src, clamped);
        if src[..icon_word_start].ends_with("Icon::") {
            return CursorContext::IconPath {
                prefix: icon_word.to_owned(),
                replace_start: icon_word_start,
                replace_end: clamped,
            };
        }

        // Check enclosing element `tag(...)`.
        let enclosing = self.enclosing_element_call(clamped);

        // 4. Typing `@...`?
        if let Some((at_start, prefix)) = scan_back_prefixed(src, clamped, b'@') {
            let trimmed_before = src[line_start..at_start].trim();
            let at_stmt_start = trimmed_before.is_empty() && enclosing.is_none();
            let in_elem_tag = enclosing.and_then(|e| {
                // Only offer element `@event` if at argument-start position (not after `=`!).
                if is_at_arg_key_position(src, e, at_start) {
                    Some(e.tag.clone())
                } else {
                    None
                }
            });
            return CursorContext::AtTrigger {
                prefix: prefix.to_owned(),
                at_start,
                replace_end: clamped,
                in_element_tag: in_elem_tag,
                at_statement_start: at_stmt_start,
            };
        }

        // 5. Inside an element's `(...)`?
        if let Some(elem) = enclosing {
            let (word_start, word) = scan_back_ident(src, clamped);
            // Find the current comma-separated segment within `elem`.
            let seg_start =
                find_current_arg_segment_start(src, elem.open_paren.unwrap_or(0) + 1, clamped);
            let seg_before = &src[seg_start..clamped];

            // Check if there is a top-level `=` before cursor inside this segment.
            if let Some(eq_rel) = find_first_top_level_eq(seg_before) {
                let lhs = seg_before[..eq_rel].trim();
                let rhs = seg_before[eq_rel + 1..].trim_start();
                // If RHS is a bare/partial identifier (not inside a complex expression like `if a { ... }`), offer prop values!
                if !lhs.starts_with('@')
                    && is_valid_ident(lhs)
                    && !rhs.contains(' ')
                    && !rhs.contains('(')
                    && !rhs.contains('{')
                    && !rhs.contains('.')
                {
                    return CursorContext::PropValue {
                        tag: elem.tag.clone(),
                        prop: lhs.to_owned(),
                        prefix: word.to_owned(),
                        replace_start: word_start,
                        replace_end: clamped,
                    };
                }
                return CursorContext::Expression {
                    prefix: word.to_owned(),
                    replace_start: word_start,
                    replace_end: clamped,
                };
            }

            // No `=` yet in this segment: check if it's the 1st positional arg of an icon tag!
            let is_first_arg = seg_start == elem.open_paren.unwrap_or(0) + 1
                || src[elem.open_paren.unwrap_or(0) + 1..seg_start]
                    .trim()
                    .is_empty();
            if is_first_arg
                && find_tag(&elem.tag).is_some_and(|t| t.first_arg_is_icon)
                && !seg_before.trim_start().starts_with('@')
            {
                return CursorContext::ElementFirstIconArg {
                    tag: elem.tag.clone(),
                    prefix: word.to_owned(),
                    replace_start: word_start,
                    replace_end: clamped,
                };
            }

            // Otherwise, we're at prop-name / bare-flag position!
            let mut used = HashSet::new();
            for a in &elem.args {
                match a {
                    CallArgKind::NamedProp { name, .. } => {
                        used.insert(name.clone());
                    }
                    CallArgKind::Positional {
                        bare_ident: Some(id),
                        ..
                    } => {
                        used.insert(id.clone());
                    }
                    CallArgKind::ShortEvent { name, .. } => {
                        used.insert(format!("@{name}"));
                    }
                    CallArgKind::Positional { .. } => {}
                }
            }
            return CursorContext::ElementPropOrFlag {
                tag: elem.tag.clone(),
                prefix: word.to_owned(),
                used_props: used,
                replace_start: word_start,
                replace_end: clamped,
            };
        }

        // 6. Beginning of a statement line?
        let (word_start, word) = scan_back_ident(src, clamped);
        let trimmed_before_word = src[line_start..word_start].trim();
        if trimmed_before_word.is_empty() || trimmed_before_word == "pub" {
            return CursorContext::StatementStart {
                prefix: word.to_owned(),
                replace_start: word_start,
                replace_end: clamped,
            };
        }

        // Handle `pub component ` or `state x = ...` expressions cleanly.
        let _ = before_cursor_on_line;
        CursorContext::Expression {
            prefix: word.to_owned(),
            replace_start: word_start,
            replace_end: clamped,
        }
    }

    /// Converts a diagnostic into an LSP [`Range`].
    pub fn diag_range(&self, src: &str, d: &Diagnostic) -> Range {
        self.lines.span_to_range(src, d.start, d.end)
    }
}

// =========================================================================
// Pass 1: Lex diagnostics, hex colors, balanced delimiters
// =========================================================================

fn check_lex_and_delimiters(
    src: &str,
    tokens: &[Token],
    colors: &mut Vec<ColorRef>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut stack: Vec<(u8, usize, usize)> = Vec::new();
    for tok in tokens {
        match tok.kind {
            TokenKind::UnterminatedString => {
                diagnostics.push(Diagnostic {
                    start: tok.start,
                    end: tok.end,
                    severity: Severity::Error,
                    message: String::from("unterminated string literal"),
                    quick_fix: None,
                });
            }
            TokenKind::HexColor => {
                let raw = tok.slice(src);
                if let Some(rgba) = parse_hex_color(raw) {
                    colors.push(ColorRef {
                        start: tok.start,
                        end: tok.end,
                        rgba,
                    });
                } else {
                    diagnostics.push(Diagnostic {
                        start: tok.start,
                        end: tok.end,
                        severity: Severity::Error,
                        message: format!(
                            "invalid hex color `{raw}` (expected #RGB, #RGBA, #RRGGBB, or #RRGGBBAA)"
                        ),
                        quick_fix: None,
                    });
                }
            }
            TokenKind::LParen => stack.push((b'(', tok.start, tok.end)),
            TokenKind::LBrace => stack.push((b'{', tok.start, tok.end)),
            TokenKind::LBracket => stack.push((b'[', tok.start, tok.end)),
            TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                let expected = match tok.kind {
                    TokenKind::RParen => b'(',
                    TokenKind::RBrace => b'{',
                    _ => b'[',
                };
                if stack.last().is_some_and(|&(open, _, _)| open == expected) {
                    stack.pop();
                } else {
                    diagnostics.push(Diagnostic {
                        start: tok.start,
                        end: tok.end,
                        severity: Severity::Error,
                        message: format!("unmatched closing delimiter `{}`", tok.slice(src)),
                        quick_fix: None,
                    });
                }
            }
            _ => {}
        }
    }
    for (open, start, end) in stack {
        diagnostics.push(Diagnostic {
            start,
            end,
            severity: Severity::Error,
            message: format!("unclosed `{}` delimiter", open as char),
            quick_fix: None,
        });
    }
}

// =========================================================================
// Pass 2: i18n references (`@t("...")` and `t("...")`)
// =========================================================================

fn collect_i18n_refs(src: &str, tokens: &[Token], out: &mut Vec<I18nRef>) {
    let mut i = 0;
    while i + 2 < tokens.len() {
        let is_t = matches!(tokens[i].kind, TokenKind::AtIdent if tokens[i].slice(src) == "@t")
            || (tokens[i].kind == TokenKind::Ident
                && tokens[i].slice(src) == "t"
                && (i == 0
                    || !matches!(tokens[i - 1].kind, TokenKind::Dot | TokenKind::ColonColon)));
        if is_t
            && tokens[i + 1].kind == TokenKind::LParen
            && tokens[i + 2].kind == TokenKind::String
        {
            let str_tok = tokens[i + 2];
            let raw = str_tok.slice(src);
            if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
                let key = &raw[1..raw.len() - 1];
                // Find closing `)` of this `@t(...)` call for inlay hints.
                let mut depth = 1_i32;
                let mut k = i + 2;
                let mut call_end = str_tok.end;
                while k < tokens.len() && depth > 0 {
                    match tokens[k].kind {
                        TokenKind::LParen => depth += 1,
                        TokenKind::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                call_end = tokens[k].end;
                                break;
                            }
                        }
                        _ => {}
                    }
                    k += 1;
                }
                out.push(I18nRef {
                    key: key.to_owned(),
                    quote_start: str_tok.start,
                    key_start: str_tok.start + 1,
                    key_end: str_tok.end - 1,
                    call_end,
                    line: str_tok.line,
                });
            }
        }
        i += 1;
    }
}

// =========================================================================
// Pass 3: `$theme` token validation
// =========================================================================

fn validate_theme_tokens(src: &str, tokens: &[Token], diagnostics: &mut Vec<Diagnostic>) {
    for tok in tokens {
        if tok.kind == TokenKind::ThemeToken {
            let raw = tok.slice(src);
            let name = &raw[1..];
            if !name.is_empty() && find_theme_token(name).is_none() {
                let suggestion = find_closest(name, THEME_TOKENS.iter().map(|t| t.name));
                let (msg, quick_fix) = if let Some(best) = suggestion {
                    (
                        format!("unknown theme token `${name}` (did you mean `${best}`?)"),
                        Some(QuickFix {
                            title: format!("Replace with `${best}`"),
                            replacement: format!("${best}"),
                        }),
                    )
                } else {
                    (format!("unknown theme token `${name}`"), None)
                };
                diagnostics.push(Diagnostic {
                    start: tok.start,
                    end: tok.end,
                    severity: Severity::Error,
                    message: msg,
                    quick_fix,
                });
            }
        }
    }
}

// =========================================================================
// Pass 4: Structural parser (components, bindings, elements, prop checks)
// =========================================================================

#[allow(clippy::too_many_arguments)]
fn parse_structure(
    src: &str,
    lines: &LineIndex,
    tokens: &[Token],
    workspace: Option<&WorkspaceIndex>,
    components: &mut Vec<LocalComponent>,
    bindings: &mut Vec<LocalBinding>,
    elements: &mut Vec<ElementCall>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    // Check raw lines for tabs (warning/error if tab-indented).
    let line_count = lines.line_count() as u32;
    for l in 0..line_count {
        let text = lines.line_text(src, l);
        if text.contains('\t') {
            let start = lines.line_start_offset(l);
            diagnostics.push(Diagnostic {
                start,
                end: start + text.len(),
                severity: Severity::Error,
                message: String::from("tabs are not allowed in .iney indentation; use spaces"),
                quick_fix: None,
            });
        }
    }

    // Group non-newline/non-comment tokens into logical statements (balancing `()`, `{}`, `[]`).
    let mut idx = 0_usize;
    let mut current_component_idx: Option<usize> = None;

    // Collect logical statements: `(start_tok_idx, end_tok_idx_excl, first_line, indent)`.
    let mut stmts: Vec<(usize, usize, u32, usize)> = Vec::new();
    while idx < tokens.len() {
        if matches!(tokens[idx].kind, TokenKind::Newline | TokenKind::Comment) {
            idx += 1;
            continue;
        }
        let start_tok = idx;
        let first_line = tokens[idx].line;
        let line_text = lines.line_text(src, first_line);
        let indent = line_text.len() - line_text.trim_start_matches(' ').len();

        let mut depth = 0_i32;
        while idx < tokens.len() {
            match tokens[idx].kind {
                TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => depth += 1,
                TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                    depth = (depth - 1).max(0);
                }
                TokenKind::Newline if depth == 0 => break,
                _ => {}
            }
            idx += 1;
        }
        stmts.push((start_tok, idx, first_line, indent));
    }

    // Precompute scope end lines for each statement based on indentation.
    let mut stmt_end_lines: Vec<u32> = Vec::with_capacity(stmts.len());
    for (s_i, &(_, end_tok, first_line, indent)) in stmts.iter().enumerate() {
        let mut last_line = tokens[end_tok.saturating_sub(1)].line.max(first_line);
        for &(ns, ne, nl, n_indent) in &stmts[s_i + 1..] {
            if n_indent <= indent {
                break;
            }
            let _ = ns;
            last_line = tokens[ne.saturating_sub(1)].line.max(nl);
        }
        stmt_end_lines.push(last_line);
    }

    // Compute enclosing block end line for siblings at same/deeper indent.
    let last_doc_line = line_count.saturating_sub(1);
    let scope_end_for_binding = |s_i: usize, indent: usize| -> u32 {
        for &(_, _, nl, n_indent) in &stmts[s_i + 1..] {
            if n_indent < indent {
                return nl.saturating_sub(1);
            }
        }
        last_doc_line
    };

    for (s_i, &(s_tok, e_tok, first_line, indent)) in stmts.iter().enumerate() {
        let slice: Vec<Token> = tokens[s_tok..e_tok]
            .iter()
            .copied()
            .filter(|t| !matches!(t.kind, TokenKind::Newline | TokenKind::Comment))
            .collect();
        if slice.is_empty() {
            continue;
        }

        // Check component declaration: `[pub[(...)]] component [pub] Name(...)`
        if let Some(comp) = try_parse_local_component(src, &slice, first_line, stmt_end_lines[s_i])
        {
            // Register component parameters as local bindings in component scope!
            for p in &comp.params {
                let kind = classify_param_type(&p.ty);
                // Locate parameter name inside header tokens.
                let (ps, pe) = find_param_name_span(src, &slice, &p.name)
                    .unwrap_or((comp.name_start, comp.name_end));
                let pline = lines.offset_to_position(src, ps).line;
                bindings.push(LocalBinding {
                    name: p.name.clone(),
                    kind,
                    ty: Some(p.ty.clone()),
                    name_start: ps,
                    name_end: pe,
                    decl_line: pline,
                    scope_start_line: comp.start_line,
                    scope_end_line: comp.end_line,
                });
            }
            current_component_idx = Some(components.len());
            components.push(comp);
            continue;
        }

        // Skip standalone `#[...]` attribute lines.
        if slice[0].kind == TokenKind::Attr {
            continue;
        }

        let first = slice[0];
        let first_text = first.slice(src);

        // Local binding declarations: `state`, `signal`, `computed`, `memo`, `let`
        if first.kind == TokenKind::Ident
            && matches!(first_text, "state" | "signal" | "computed" | "memo" | "let")
        {
            let scope_end = scope_end_for_binding(s_i, indent);
            extract_local_binding(src, &slice, first_text, first_line, scope_end, bindings);
            continue;
        }

        // Control-flow statements: `when`, `if`, `else`, `for`, `empty`, `slot`, `@for`, `@if`, `@match`, `@view`, `@children`
        if first.kind == TokenKind::Ident
            && matches!(
                first_text,
                "when" | "if" | "else" | "for" | "empty" | "slot" | "match"
            )
        {
            if first_text == "for" {
                let scope_end = stmt_end_lines[s_i];
                extract_for_bindings(src, &slice, first_line, scope_end, bindings);
            }
            continue;
        }
        if first.kind == TokenKind::AtIdent
            && matches!(
                first_text,
                "@for" | "@if" | "@match" | "@view" | "@children"
            )
        {
            if first_text == "@for" {
                let scope_end = stmt_end_lines[s_i];
                extract_for_bindings(src, &slice, first_line, scope_end, bindings);
            }
            continue;
        }

        // `@match` arm line (`Pat =>`): skip tag validation.
        if slice.iter().any(|t| t.kind == TokenKind::FatArrow)
            && !slice
                .iter()
                .take_while(|t| t.kind != TokenKind::FatArrow)
                .any(|t| {
                    t.kind == TokenKind::LParen
                        && first.kind == TokenKind::Ident
                        && find_tag(first_text).is_some()
                })
        {
            continue;
        }

        // Legacy colon property line (`p: 16px`, `bg: #111`): validate property name only!
        if slice.len() >= 2 && slice[1].kind == TokenKind::Colon {
            let prop_name = first_text;
            let is_known = find_prop(None, prop_name).is_some()
                || prop_name.starts_with("bind_")
                || prop_name.starts_with("on_")
                || prop_name.starts_with('@');
            if !is_known {
                diagnostics.push(Diagnostic {
                    start: first.start,
                    end: first.end,
                    severity: Severity::Warning,
                    message: format!("unknown .iney property '{prop_name}'"),
                    quick_fix: None,
                });
            }
            continue;
        }

        // Element call: `tag(...)` or bare `tag`
        if first.kind == TokenKind::Ident {
            let is_custom = first_text
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_uppercase);
            let known_tag = find_tag(first_text);
            let mut open_paren = None;
            let mut close_paren = None;
            let mut args = Vec::new();

            if slice.get(1).is_some_and(|t| t.kind == TokenKind::LParen) {
                open_paren = Some(slice[1].start);
                // Find matching `)` at depth 0.
                let mut depth = 0_i32;
                let mut close_idx = None;
                for (k, tok) in slice.iter().enumerate().skip(1) {
                    match tok.kind {
                        TokenKind::LParen => depth += 1,
                        TokenKind::RParen => {
                            depth -= 1;
                            if depth == 0 {
                                close_paren = Some(tok.start);
                                close_idx = Some(k);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let inner_end = close_idx.unwrap_or(slice.len());
                args = parse_call_args(src, &slice[2..inner_end]);
            }

            let elem = ElementCall {
                tag: first_text.to_owned(),
                tag_start: first.start,
                tag_end: first.end,
                line: first_line,
                indent,
                open_paren,
                close_paren,
                args,
                end_line: stmt_end_lines[s_i],
            };

            // Validate unknown lowercase tags (skip custom PascalCase components and known tags).
            if known_tag.is_none() && !is_custom {
                let in_ws = workspace.is_some_and(|w| w.components.contains_key(first_text))
                    || components.iter().any(|c| c.name == first_text);
                if !in_ws {
                    let suggestion = find_closest(first_text, TAGS.iter().map(|t| t.name));
                    let (msg, quick_fix) = if let Some(best) = suggestion {
                        (
                            format!("unknown .iney tag '{first_text}' (did you mean `{best}`?)"),
                            Some(QuickFix {
                                title: format!("Replace with `{best}`"),
                                replacement: best.to_owned(),
                            }),
                        )
                    } else {
                        (
                            format!(
                                "unknown .iney tag '{first_text}' (custom components must start with an uppercase letter)"
                            ),
                            None,
                        )
                    };
                    diagnostics.push(Diagnostic {
                        start: first.start,
                        end: first.end,
                        severity: Severity::Error,
                        message: msg,
                        quick_fix,
                    });
                }
            }

            // Validate element props, flags, enum values, icons, events, and tooltip pairs.
            validate_element(src, &elem, workspace, components, diagnostics);

            // Check `split` child count (must be 2 direct children) if the file has no syntax errors.
            if elem.tag == "split" {
                let direct_children = count_direct_children(&stmts, s_i);
                if direct_children != 2 {
                    diagnostics.push(Diagnostic {
                        start: elem.tag_start,
                        end: elem.tag_end,
                        severity: Severity::Error,
                        message: format!(
                            "`split` requires exactly 2 indented children (found {direct_children})"
                        ),
                        quick_fix: None,
                    });
                }
            }

            elements.push(elem);
        }
    }

    let _ = current_component_idx;
}

fn count_direct_children(stmts: &[(usize, usize, u32, usize)], parent_idx: usize) -> usize {
    let parent_indent = stmts[parent_idx].3;
    let mut child_indent: Option<usize> = None;
    let mut count = 0_usize;
    for &(_, _, _, ind) in &stmts[parent_idx + 1..] {
        if ind <= parent_indent {
            break;
        }
        let target = *child_indent.get_or_insert(ind);
        if ind == target {
            count += 1;
        }
    }
    count
}

fn validate_element(
    src: &str,
    elem: &ElementCall,
    workspace: Option<&WorkspaceIndex>,
    local_components: &[LocalComponent],
    diagnostics: &mut Vec<Diagnostic>,
) {
    let tag_spec = find_tag(&elem.tag);
    let custom_params: Option<&[ComponentParam]> = if tag_spec.is_none() {
        local_components
            .iter()
            .find(|c| c.name == elem.tag)
            .map(|c| c.params.as_slice())
            .or_else(|| {
                workspace
                    .and_then(|w| w.components.get(&elem.tag))
                    .map(|c| c.params.as_slice())
            })
    } else {
        None
    };

    let mut has_tooltip = false;
    let mut tooltip_dep_span: Option<(&str, usize, usize)> = None;
    let mut pos_idx = 0_usize;

    for arg in &elem.args {
        match arg {
            CallArgKind::NamedProp {
                name,
                name_start,
                name_end,
                val_start,
                val_end,
                is_reactive,
                ..
            } => {
                if name == "tooltip" {
                    has_tooltip = true;
                } else if matches!(name.as_str(), "tooltip_shortcut" | "tooltip_placement") {
                    tooltip_dep_span = Some((name.as_str(), *name_start, *name_end));
                }

                if let Some(ts) = tag_spec {
                    if let Some(prop_spec) = find_prop(Some(ts.name), name) {
                        // Validate enum value when static single identifier.
                        if !*is_reactive
                            && !prop_spec.enum_values.is_empty()
                            && *val_start < *val_end
                        {
                            let raw_val = src[*val_start..*val_end].trim();
                            // Allow Rust expressions (`foo.bar`, `MyEnum::A`, numbers for weight/size, `true`/`false`).
                            let is_plain_ident = is_valid_ident(raw_val)
                                && !raw_val
                                    .chars()
                                    .next()
                                    .is_some_and(|c| c.is_ascii_uppercase());
                            let allow_number =
                                matches!(name.as_str(), "weight" | "font_weight" | "size");
                            let is_known_enum =
                                prop_spec.enum_values.iter().any(|&(v, _)| v == raw_val);
                            // Only flag enum typos for strict enum props (align, justify, overflow, cursor, text_wrap, text_align, role, variant, placement, tooltip_placement, orientation).
                            let is_strict_enum = matches!(
                                name.as_str(),
                                "align"
                                    | "justify"
                                    | "overflow"
                                    | "cursor"
                                    | "text_wrap"
                                    | "text_align"
                                    | "role"
                                    | "variant"
                                    | "placement"
                                    | "tooltip_placement"
                                    | "orientation"
                            );
                            if is_strict_enum && is_plain_ident && !is_known_enum && !allow_number {
                                let valid_list: Vec<&str> =
                                    prop_spec.enum_values.iter().map(|&(v, _)| v).collect();
                                let suggestion = find_closest(raw_val, valid_list.iter().copied());
                                let quick_fix = suggestion.map(|best| QuickFix {
                                    title: format!("Replace with `{best}`"),
                                    replacement: best.to_owned(),
                                });
                                diagnostics.push(Diagnostic {
                                    start: *val_start,
                                    end: *val_end,
                                    severity: Severity::Error,
                                    message: format!(
                                        "invalid `{name} = {raw_val}` (expected one of: {})",
                                        valid_list.join(", ")
                                    ),
                                    quick_fix,
                                });
                            }
                        }
                    } else {
                        let all_props = ts
                            .specific_props
                            .iter()
                            .chain(COMMON_PROPS.iter())
                            .map(|p| p.name);
                        let suggestion = find_closest(name, all_props);
                        let (msg, quick_fix) = if let Some(best) = suggestion {
                            (
                                format!(
                                    "unknown property `{name}` on `{}` (did you mean `{best}`?)",
                                    ts.name
                                ),
                                Some(QuickFix {
                                    title: format!("Replace with `{best}`"),
                                    replacement: best.to_owned(),
                                }),
                            )
                        } else {
                            (format!("unknown property `{name}` on `{}`", ts.name), None)
                        };
                        diagnostics.push(Diagnostic {
                            start: *name_start,
                            end: *name_end,
                            severity: Severity::Error,
                            message: msg,
                            quick_fix,
                        });
                    }
                } else if let Some(params) = custom_params
                    && !params.iter().any(|p| p.name == *name)
                    && name != "children"
                {
                    let suggestion = find_closest(name, params.iter().map(|p| p.name.as_str()));
                    let (msg, quick_fix) = if let Some(best) = suggestion {
                        (
                            format!(
                                "unknown parameter `{name}` on component `{}` (did you mean `{best}`?)",
                                elem.tag
                            ),
                            Some(QuickFix {
                                title: format!("Replace with `{best}`"),
                                replacement: best.to_owned(),
                            }),
                        )
                    } else {
                        (
                            format!("unknown parameter `{name}` on component `{}`", elem.tag),
                            None,
                        )
                    };
                    diagnostics.push(Diagnostic {
                        start: *name_start,
                        end: *name_end,
                        severity: Severity::Error,
                        message: msg,
                        quick_fix,
                    });
                }
            }

            CallArgKind::ShortEvent {
                name,
                at_start,
                name_end,
                ..
            } => {
                if let Some(ts) = tag_spec
                    && find_event(Some(ts.name), name).is_none()
                {
                    let all_ev = ts
                        .extra_events
                        .iter()
                        .chain(SHORT_EVENTS.iter())
                        .map(|e| e.name);
                    let suggestion = find_closest(name, all_ev);
                    let (msg, quick_fix) = if let Some(best) = suggestion {
                        (
                            format!("unknown event `@{name}` (did you mean `@{best}`?)"),
                            Some(QuickFix {
                                title: format!("Replace with `@{best}`"),
                                replacement: format!("@{best}"),
                            }),
                        )
                    } else {
                        (format!("unknown short event `@{name}`"), None)
                    };
                    diagnostics.push(Diagnostic {
                        start: *at_start,
                        end: *name_end,
                        severity: Severity::Error,
                        message: msg,
                        quick_fix,
                    });
                }
            }

            CallArgKind::Positional {
                start,
                end,
                is_reactive,
                bare_ident,
            } => {
                if let Some(ts) = tag_spec {
                    if pos_idx == 0 && ts.first_arg_is_icon && !*is_reactive {
                        // Validate bare PascalCase `Icon` variant name.
                        if let Some(id) = bare_ident
                            && id.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                            && find_icon(id).is_none()
                        {
                            let suggestion = find_closest(id, ICONS.iter().map(|i| i.name));
                            let (msg, quick_fix) = if let Some(best) = suggestion {
                                (
                                    format!(
                                        "unknown `Icon` variant `{id}` (did you mean `{best}`?)"
                                    ),
                                    Some(QuickFix {
                                        title: format!("Replace with `{best}`"),
                                        replacement: best.to_owned(),
                                    }),
                                )
                            } else {
                                (format!("unknown `Icon` variant `{id}`"), None)
                            };
                            diagnostics.push(Diagnostic {
                                start: *start,
                                end: *end,
                                severity: Severity::Error,
                                message: msg,
                                quick_fix,
                            });
                        }
                    } else if pos_idx >= ts.pos_params.len()
                        && !*is_reactive
                        && let Some(flag) = bare_ident
                        && !is_valid_flag_for_tag(Some(ts.name), flag)
                    {
                        let all_flags = BARE_FLAGS
                            .iter()
                            .map(|f| f.name)
                            .chain(ts.extra_flags.iter().copied());
                        let suggestion = find_closest(flag, all_flags);
                        let (msg, quick_fix) = if let Some(best) = suggestion {
                            (
                                format!(
                                    "unknown flag `{flag}` on `{}` (did you mean `{best}`?)",
                                    ts.name
                                ),
                                Some(QuickFix {
                                    title: format!("Replace with `{best}`"),
                                    replacement: best.to_owned(),
                                }),
                            )
                        } else {
                            (format!("unknown flag `{flag}` on `{}`", ts.name), None)
                        };
                        diagnostics.push(Diagnostic {
                            start: *start,
                            end: *end,
                            severity: Severity::Error,
                            message: msg,
                            quick_fix,
                        });
                    }
                }
                pos_idx += 1;
            }
        }
    }

    if !has_tooltip && let Some((dep, s, e)) = tooltip_dep_span {
        diagnostics.push(Diagnostic {
            start: s,
            end: e,
            severity: Severity::Error,
            message: format!("`{dep}` requires a `tooltip = ...` property on the same element"),
            quick_fix: None,
        });
    }
}

fn parse_call_args(src: &str, inner: &[Token]) -> Vec<CallArgKind> {
    let mut out = Vec::new();
    let mut seg_start = 0_usize;
    let mut depth = 0_i32;

    let mut segments: Vec<&[Token]> = Vec::new();
    for (i, tok) in inner.iter().enumerate() {
        match tok.kind {
            TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => depth += 1,
            TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => {
                depth = (depth - 1).max(0);
            }
            TokenKind::Comma if depth == 0 => {
                if seg_start < i {
                    segments.push(&inner[seg_start..i]);
                }
                seg_start = i + 1;
            }
            _ => {}
        }
    }
    if seg_start < inner.len() {
        segments.push(&inner[seg_start..]);
    }

    for seg in segments {
        if seg.is_empty() {
            continue;
        }
        // Find first top-level `=` (single Eq).
        let mut d = 0_i32;
        let mut eq_idx = None;
        for (i, tok) in seg.iter().enumerate() {
            match tok.kind {
                TokenKind::LParen | TokenKind::LBrace | TokenKind::LBracket => d += 1,
                TokenKind::RParen | TokenKind::RBrace | TokenKind::RBracket => d = (d - 1).max(0),
                TokenKind::Eq if d == 0 => {
                    eq_idx = Some(i);
                    break;
                }
                _ => {}
            }
        }

        if let Some(eq_i) = eq_idx {
            let lhs = &seg[..eq_i];
            let rhs = &seg[eq_i + 1..];
            let val_start = rhs.first().map_or(seg[eq_i].end, |t| t.start);
            let val_end = rhs.last().map_or(seg[eq_i].end, |t| t.end);

            if lhs.first().is_some_and(|t| t.kind == TokenKind::AtIdent) {
                let at_tok = lhs[0];
                let name = at_tok.slice(src)[1..].to_owned();
                let mut params = Vec::new();
                if lhs.len() >= 3 && lhs[1].kind == TokenKind::LParen {
                    for pt in &lhs[2..lhs.len() - 1] {
                        if pt.kind == TokenKind::Ident && pt.slice(src) != "_" {
                            params.push((pt.slice(src).to_owned(), pt.start, pt.end));
                        }
                    }
                }
                out.push(CallArgKind::ShortEvent {
                    name,
                    at_start: at_tok.start,
                    name_end: at_tok.end,
                    params,
                    eq_offset: seg[eq_i].start,
                    val_start,
                    val_end,
                });
            } else if lhs.len() == 1 && lhs[0].kind == TokenKind::Ident {
                let is_reactive = rhs
                    .first()
                    .is_some_and(|t| matches!(t.kind, TokenKind::AtIdent | TokenKind::AtBare));
                out.push(CallArgKind::NamedProp {
                    name: lhs[0].slice(src).to_owned(),
                    name_start: lhs[0].start,
                    name_end: lhs[0].end,
                    eq_offset: seg[eq_i].start,
                    val_start,
                    val_end,
                    is_reactive,
                });
            }
        } else {
            let start = seg[0].start;
            let end = seg[seg.len() - 1].end;
            let is_reactive = matches!(seg[0].kind, TokenKind::AtIdent | TokenKind::AtBare);
            let bare_ident = if seg.len() == 1 && seg[0].kind == TokenKind::Ident {
                Some(seg[0].slice(src).to_owned())
            } else {
                None
            };
            out.push(CallArgKind::Positional {
                start,
                end,
                is_reactive,
                bare_ident,
            });
        }
    }

    out
}

fn try_parse_local_component(
    src: &str,
    slice: &[Token],
    start_line: u32,
    end_line: u32,
) -> Option<LocalComponent> {
    let mut k = 0_usize;
    let mut vis = String::new();
    if slice
        .get(k)
        .is_some_and(|t| t.kind == TokenKind::Ident && t.slice(src) == "pub")
    {
        let vis_start = slice[k].start;
        k += 1;
        if slice.get(k).is_some_and(|t| t.kind == TokenKind::LParen) {
            while k < slice.len() && slice[k].kind != TokenKind::RParen {
                k += 1;
            }
            if k < slice.len() {
                src[vis_start..slice[k].end].clone_into(&mut vis);
                k += 1;
            }
        } else {
            vis = String::from("pub");
        }
    }
    if !slice
        .get(k)
        .is_some_and(|t| t.kind == TokenKind::Ident && t.slice(src) == "component")
    {
        return None;
    }
    k += 1;
    // Legacy `component pub Name(`.
    if vis.is_empty()
        && slice
            .get(k)
            .is_some_and(|t| t.kind == TokenKind::Ident && t.slice(src) == "pub")
    {
        let vis_start = slice[k].start;
        k += 1;
        if slice.get(k).is_some_and(|t| t.kind == TokenKind::LParen) {
            while k < slice.len() && slice[k].kind != TokenKind::RParen {
                k += 1;
            }
            if k < slice.len() {
                src[vis_start..slice[k].end].clone_into(&mut vis);
                k += 1;
            }
        } else {
            vis = String::from("pub");
        }
    }
    let name_tok = *slice.get(k)?;
    if name_tok.kind != TokenKind::Ident {
        return None;
    }
    k += 1;
    let open_tok = *slice.get(k)?;
    if open_tok.kind != TokenKind::LParen {
        return None;
    }
    let close_tok = slice.last()?;
    let param_str = if close_tok.kind == TokenKind::RParen && close_tok.start > open_tok.end {
        &src[open_tok.end..close_tok.start]
    } else if open_tok.end <= src.len() {
        &src[open_tok.end..close_tok.end]
    } else {
        ""
    };
    let params = parse_param_list(param_str);
    Some(LocalComponent {
        name: name_tok.slice(src).to_owned(),
        vis,
        params,
        name_start: name_tok.start,
        name_end: name_tok.end,
        start_line,
        end_line,
        header_end_offset: close_tok.end,
    })
}

fn find_param_name_span(src: &str, slice: &[Token], param_name: &str) -> Option<(usize, usize)> {
    for i in 0..slice.len().saturating_sub(1) {
        if slice[i].kind == TokenKind::Ident
            && slice[i].slice(src) == param_name
            && slice[i + 1].kind == TokenKind::Colon
        {
            return Some((slice[i].start, slice[i].end));
        }
    }
    None
}

fn classify_param_type(ty: &str) -> LocalBindingKind {
    let t = ty.trim();
    if t.starts_with("Signal<") || t.contains("::Signal<") {
        LocalBindingKind::ParamSignal
    } else if t.starts_with("ReadSignal<")
        || t.contains("::ReadSignal<")
        || t.starts_with("Memo<")
        || t.contains("::Memo<")
    {
        LocalBindingKind::ParamReadSignal
    } else if t.starts_with("impl Fn") || t.contains("Fn(") {
        LocalBindingKind::ParamCallback
    } else {
        LocalBindingKind::Param
    }
}

fn extract_local_binding(
    src: &str,
    slice: &[Token],
    kw: &str,
    decl_line: u32,
    scope_end_line: u32,
    bindings: &mut Vec<LocalBinding>,
) {
    let mut k = 1_usize;
    if slice
        .get(k)
        .is_some_and(|t| t.kind == TokenKind::Ident && t.slice(src) == "mut")
    {
        k += 1;
    }
    let Some(name_tok) = slice.get(k) else {
        return;
    };
    if name_tok.kind != TokenKind::Ident {
        return;
    }
    let name = name_tok.slice(src);
    if name == "_" {
        return;
    }
    let kind = match kw {
        "state" => LocalBindingKind::State,
        "signal" => LocalBindingKind::Signal,
        "computed" => LocalBindingKind::Computed,
        "memo" => LocalBindingKind::Memo,
        _ => LocalBindingKind::Let,
    };
    // Optional explicit `: Type` before `=`.
    let ty = if slice.get(k + 1).is_some_and(|t| t.kind == TokenKind::Colon) {
        let ty_start = slice.get(k + 2).map(|t| t.start);
        let eq_pos = slice[k + 2..]
            .iter()
            .find(|t| t.kind == TokenKind::Eq)
            .map(|t| t.start);
        ty_start.and_then(|s| eq_pos.map(|e| src[s..e].trim().to_owned()))
    } else {
        None
    };

    bindings.push(LocalBinding {
        name: name.to_owned(),
        kind,
        ty,
        name_start: name_tok.start,
        name_end: name_tok.end,
        decl_line,
        scope_start_line: decl_line,
        scope_end_line,
    });
}

fn extract_for_bindings(
    src: &str,
    slice: &[Token],
    decl_line: u32,
    scope_end_line: u32,
    bindings: &mut Vec<LocalBinding>,
) {
    for tok in slice.iter().skip(1) {
        if tok.kind == TokenKind::Ident && tok.slice(src) == "in" {
            break;
        }
        if tok.kind == TokenKind::Ident {
            let name = tok.slice(src);
            if name != "_"
                && !matches!(name, "mut" | "ref")
                && !name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
            {
                bindings.push(LocalBinding {
                    name: name.to_owned(),
                    kind: LocalBindingKind::ForVar,
                    ty: None,
                    name_start: tok.start,
                    name_end: tok.end,
                    decl_line,
                    scope_start_line: decl_line,
                    scope_end_line,
                });
            }
        }
    }
}

// =========================================================================
// Folding ranges
// =========================================================================

fn compute_folding_ranges(
    src: &str,
    lines: &LineIndex,
    elements: &[ElementCall],
) -> Vec<(u32, u32)> {
    let mut ranges = Vec::new();
    let count = lines.line_count() as u32;
    let mut non_empty: Vec<(u32, usize)> = Vec::new();
    for l in 0..count {
        let t = lines.line_text(src, l);
        let trimmed = t.trim();
        if !trimmed.is_empty() && !trimmed.starts_with("//") {
            let ind = t.len() - t.trim_start_matches(' ').len();
            non_empty.push((l, ind));
        }
    }
    for i in 0..non_empty.len() {
        let (start_line, ind) = non_empty[i];
        let mut last = start_line;
        for &(nl, n_ind) in &non_empty[i + 1..] {
            if n_ind <= ind {
                break;
            }
            last = nl;
        }
        if last > start_line {
            ranges.push((start_line, last));
        }
    }
    // Also add multi-line element header folds if not already present.
    for e in elements {
        if let Some(close) = e.close_paren {
            let close_line = lines.offset_to_position(src, close).line;
            if close_line > e.line && !ranges.iter().any(|&(s, _)| s == e.line) {
                ranges.push((e.line, close_line));
            }
        }
    }
    ranges
}

// =========================================================================
// Cursor context helpers
// =========================================================================

fn detect_i18n_string_context(src: &str, offset: usize) -> Option<CursorContext> {
    // Search backward on the current line for `@t("` or `t("`.
    let line_start = src[..offset].rfind('\n').map_or(0, |p| p + 1);
    let line_before = &src[line_start..offset];
    let quote_rel = line_before.rfind('"')?;
    // Ensure there's an odd number of unescaped quotes before cursor (meaning we are inside a string).
    let mut quotes = 0_usize;
    let bytes = line_before.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            quotes += 1;
        }
        i += 1;
    }
    if quotes.is_multiple_of(2) {
        return None;
    }
    let before_quote = line_before[..quote_rel].trim_end();
    let before_paren = before_quote.strip_suffix('(')?.trim_end();
    let is_t_call = before_paren.ends_with("@t")
        || (before_paren.ends_with('t')
            && !before_paren
                .as_bytes()
                .get(before_paren.len().saturating_sub(2))
                .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'.'));
    if !is_t_call {
        return None;
    }

    let key_start = line_start + quote_rel + 1;
    let prefix = src[key_start..offset].to_owned();
    // Extend replace_end to closing quote on the same line if present.
    let line_end = src[offset..].find('\n').map_or(src.len(), |p| offset + p);
    let replace_end = src[offset..line_end]
        .find('"')
        .map_or(offset, |p| offset + p);

    Some(CursorContext::InsideI18nString {
        prefix,
        replace_start: key_start,
        replace_end,
    })
}

fn scan_back_prefixed(src: &str, offset: usize, sigil: u8) -> Option<(usize, &str)> {
    let bytes = src.as_bytes();
    let mut start = offset;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    if start > 0 && bytes[start - 1] == sigil {
        Some((start - 1, &src[start..offset]))
    } else {
        None
    }
}

fn scan_back_ident(src: &str, offset: usize) -> (usize, &str) {
    let bytes = src.as_bytes();
    let mut start = offset;
    while start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
        start -= 1;
    }
    (start, &src[start..offset])
}

fn find_current_arg_segment_start(src: &str, body_start: usize, offset: usize) -> usize {
    let bytes = src.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut last_comma = body_start;
    let mut i = body_start;
    while i < offset && i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = (depth - 1).max(0),
            b',' if depth == 0 => last_comma = i + 1,
            _ => {}
        }
        i += 1;
    }
    last_comma
}

fn find_first_top_level_eq(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = (depth - 1).max(0),
            b'=' if depth == 0 => {
                let prev = i.checked_sub(1).and_then(|p| bytes.get(p)).copied();
                let next = bytes.get(i + 1).copied();
                if !matches!(prev, Some(b'=' | b'!' | b'<' | b'>'))
                    && !matches!(next, Some(b'=' | b'>'))
                {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn is_at_arg_key_position(src: &str, elem: &ElementCall, offset: usize) -> bool {
    let body_start = elem.open_paren.unwrap_or(0) + 1;
    if offset < body_start {
        return false;
    }
    let seg_start = find_current_arg_segment_start(src, body_start, offset);
    let seg_before = &src[seg_start..offset];
    find_first_top_level_eq(seg_before).is_none()
}

pub fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Computes the 0-based active parameter index inside `elem` at `offset` (for `signatureHelp`).
pub fn active_call_arg_index(
    src: &str,
    elem: &ElementCall,
    offset: usize,
) -> (usize, Option<String>) {
    let body_start = elem.open_paren.unwrap_or(0) + 1;
    if offset < body_start {
        return (0, None);
    }
    let bytes = src.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut comma_count = 0_usize;
    let mut last_seg = body_start;
    let mut i = body_start;
    while i < offset && i < bytes.len() {
        let b = bytes[i];
        if in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth = (depth - 1).max(0),
            b',' if depth == 0 => {
                comma_count += 1;
                last_seg = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    let seg = &src[last_seg..offset];
    let named = find_first_top_level_eq(seg).map(|eq| seg[..eq].trim().to_owned());
    (comma_count, named)
}
