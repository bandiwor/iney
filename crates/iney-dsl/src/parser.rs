//! Indentation-sensitive Sass-style parser for `.iney` UI screen files.

use crate::ast::{
    ArgExpr, ComponentDef, DslError, DslFile, ElementNode, Prop, PropKind, SpanInfo, Stmt, Value,
};

#[derive(Debug)]
struct LogicalLine {
    indent: usize,
    line_no: usize,
    col: usize,
    text: String,
}

/// Parses a complete `.iney` source string into a [`DslFile`] AST.
pub fn parse_dsl(src: &str) -> Result<DslFile, DslError> {
    let lines = collect_logical_lines(src)?;
    let mut cursor = 0_usize;
    let base_indent = lines.first().map_or(0, |l| l.indent);
    let items = parse_block(&lines, &mut cursor, base_indent)?;
    if cursor < lines.len() {
        let rem = &lines[cursor];
        return Err(DslError::new(
            rem.line_no,
            rem.col,
            "unexpected indentation level",
        ));
    }
    Ok(DslFile { items })
}

/// Parses one or more reusable `component Name(params...)` definitions from a `.iney` file.
pub fn parse_component_file(src: &str) -> Result<Vec<ComponentDef>, DslError> {
    let lines = collect_logical_lines(src)?;
    if lines.is_empty() {
        return Err(DslError::new(
            1,
            1,
            "empty `.iney` component file: expected `component Name(...)`",
        ));
    }
    let base_indent = lines[0].indent;
    let mut cursor = 0_usize;
    let mut defs = Vec::new();

    while cursor < lines.len() {
        let line = &lines[cursor];
        if line.indent != base_indent {
            return Err(DslError::new(
                line.line_no,
                line.col,
                "unexpected indentation at top level of `.iney` component file",
            ));
        }
        let span = SpanInfo {
            line: line.line_no,
            col: line.col,
        };
        let (vis, name, params) = parse_component_header(&line.text, span)?;
        cursor += 1;
        let body = parse_optional_children(&lines, &mut cursor, base_indent)?;
        if body.is_empty() {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("`component {name}` must have an indented UI body"),
            ));
        }
        defs.push(ComponentDef {
            vis,
            name,
            params,
            body,
            span,
        });
    }
    Ok(defs)
}

fn parse_component_header(raw: &str, span: SpanInfo) -> Result<(String, String, String), DslError> {
    let mut rest = raw.trim();
    let vis = if let Some(after_pub) = rest.strip_prefix("pub") {
        let after_ws = after_pub.trim_start();
        if after_pub.starts_with('(') {
            let close = after_pub.find(')').ok_or_else(|| {
                DslError::new(
                    span.line,
                    span.col,
                    "unclosed visibility specifier `pub(...)`",
                )
            })?;
            let vis_str = format!("pub{}", &after_pub[..=close]);
            rest = after_pub[close + 1..].trim_start();
            vis_str
        } else if after_pub.starts_with(char::is_whitespace) {
            rest = after_ws;
            String::from("pub")
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    let after_kw = rest.strip_prefix("component ").ok_or_else(|| {
        DslError::new(
            span.line,
            span.col,
            format!(
                "expected `[pub] component Name(...)` in `.iney` component file, found `{}`",
                raw.trim()
            ),
        )
    })?;
    let after_kw = after_kw.trim();
    let paren_idx = after_kw.find('(').ok_or_else(|| {
        DslError::new(
            span.line,
            span.col,
            "expected parameter list `(...)` after component name",
        )
    })?;
    if !after_kw.ends_with(')') {
        return Err(DslError::new(
            span.line,
            span.col,
            "expected closing `)` at end of component parameter list",
        ));
    }
    let name = after_kw[..paren_idx].trim();
    if !is_valid_ident(name) {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("invalid component name `{name}`"),
        ));
    }
    let params = after_kw[paren_idx + 1..after_kw.len() - 1]
        .trim()
        .to_owned();
    Ok((vis, name.to_owned(), params))
}

/// Joins multi-line `(...)` / `{...}` / `[...]` headers into logical indented lines and strips comments.
fn collect_logical_lines(src: &str) -> Result<Vec<LogicalLine>, DslError> {
    let raw_lines: Vec<&str> = src.lines().collect();
    let mut out = Vec::new();
    let mut i = 0_usize;

    while i < raw_lines.len() {
        let line_no = i + 1;
        let raw = raw_lines[i];
        let cleaned = strip_line_comment(raw);
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || (trimmed.starts_with('#') && !trimmed.starts_with("#[")) {
            i += 1;
            continue;
        }

        let (indent, col) = measure_indent(raw);
        let mut combined = trimmed.to_owned();
        let mut depth = bracket_balance(&combined, line_no, col)?;

        while depth > 0 {
            i += 1;
            if i >= raw_lines.len() {
                return Err(DslError::new(
                    line_no,
                    col,
                    "unclosed `(`, `[`, or `{` before end of file",
                ));
            }
            let next_clean = strip_line_comment(raw_lines[i]);
            let next_trim = next_clean.trim();
            if next_trim.is_empty() || (next_trim.starts_with('#') && !next_trim.starts_with("#["))
            {
                continue;
            }
            combined.push(' ');
            combined.push_str(next_trim);
            depth = bracket_balance(&combined, i + 1, 1)?;
        }

        out.push(LogicalLine {
            indent,
            line_no,
            col,
            text: combined,
        });
        i += 1;
    }

    Ok(out)
}

fn measure_indent(raw: &str) -> (usize, usize) {
    let mut indent = 0_usize;
    let mut col = 1_usize;
    for ch in raw.chars() {
        match ch {
            ' ' => {
                indent += 1;
                col += 1;
            }
            '\t' => {
                indent += 4;
                col += 1;
            }
            _ => break,
        }
    }
    (indent, col)
}

/// Strips `// ...` comments while respecting string literals `"..."`.
fn strip_line_comment(raw: &str) -> &str {
    let bytes = raw.as_bytes();
    let mut in_str = false;
    let mut i = 0_usize;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
        } else {
            if bytes[i] == b'"' {
                in_str = true;
                i += 1;
                continue;
            }
            if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                return &raw[..i];
            }
            i += 1;
        }
    }
    raw
}

fn bracket_balance(s: &str, line_no: usize, col: usize) -> Result<i32, DslError> {
    let mut depth = 0_i32;
    let mut in_str = false;
    let bytes = s.as_bytes();
    let mut i = 0_usize;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    return Err(DslError::new(
                        line_no,
                        col + i,
                        "unexpected closing delimiter",
                    ));
                }
            }
            _ => {}
        }
        i += 1;
    }
    if in_str {
        return Err(DslError::new(line_no, col, "unterminated string literal"));
    }
    Ok(depth)
}

fn parse_block(
    lines: &[LogicalLine],
    cursor: &mut usize,
    expected_indent: usize,
) -> Result<Vec<Stmt>, DslError> {
    let mut stmts = Vec::new();

    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < expected_indent {
            break;
        }
        if line.indent > expected_indent {
            return Err(DslError::new(
                line.line_no,
                line.col,
                format!(
                    "unexpected indentation (expected {expected_indent} spaces, found {})",
                    line.indent
                ),
            ));
        }

        let span = SpanInfo {
            line: line.line_no,
            col: line.col,
        };
        let text = line.text.as_str();

        // `else` / `empty` without matching `if` / `@if` / `@for` is an error.
        if text == "else" || text.starts_with("else ") {
            return Err(DslError::new(
                span.line,
                span.col,
                "`else` without matching `if` or `@if`",
            ));
        }
        if text == "empty" {
            return Err(DslError::new(
                span.line,
                span.col,
                "`empty` without matching `@for`",
            ));
        }

        *cursor += 1;

        if let Some(cond) = text.strip_prefix("when ") {
            let children = parse_optional_children(lines, cursor, expected_indent)?;
            stmts.push(Stmt::When {
                cond: cond.trim().to_owned(),
                children,
                span,
            });
            continue;
        }

        if let Some(cond) = text.strip_prefix("if ") {
            let then_branch = parse_optional_children(lines, cursor, expected_indent)?;
            let else_branch = parse_optional_else(lines, cursor, expected_indent)?;
            stmts.push(Stmt::If {
                cond: cond.trim().to_owned(),
                then_branch,
                else_branch,
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("@if ") {
            let cond = rest.trim().to_owned();
            let is_if_let = cond.starts_with("let ");
            let then_branch = parse_optional_children(lines, cursor, expected_indent)?;
            let else_branch = parse_optional_reactive_else(lines, cursor, expected_indent)?;
            stmts.push(Stmt::ReactiveIf {
                cond,
                is_if_let,
                then_branch,
                else_branch,
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("@match ") {
            let scrutinee = rest.trim().to_owned();
            if scrutinee.is_empty() {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    "expected expression after `@match`",
                ));
            }
            let arms = parse_match_arms(lines, cursor, expected_indent, span)?;
            stmts.push(Stmt::ReactiveMatch {
                scrutinee,
                arms,
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("@for ") {
            let Some((pat, rhs)) = rest.split_once(" in ") else {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    "expected `@for <pattern> in <iterator> [when <guard>]`",
                ));
            };
            let (iter, guard) = match split_top_level_keyword(rhs, " when ") {
                Some((it, g)) => (it.trim().to_owned(), Some(g.trim().to_owned())),
                None => (rhs.trim().to_owned(), None),
            };
            let children = parse_optional_children(lines, cursor, expected_indent)?;
            let empty = parse_optional_empty(lines, cursor, expected_indent)?;
            stmts.push(Stmt::ReactiveFor {
                pat: pat.trim().to_owned(),
                iter,
                guard,
                children,
                empty,
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("for ") {
            let Some((pat, iter)) = rest.split_once(" in ") else {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    "expected `for <pattern> in <iterator>`",
                ));
            };
            let children = parse_optional_children(lines, cursor, expected_indent)?;
            stmts.push(Stmt::For {
                pat: pat.trim().to_owned(),
                iter: iter.trim().to_owned(),
                children,
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("slot ") {
            let name = rest.trim();
            if !is_valid_ident(name) {
                return Err(DslError::new(
                    span.line,
                    span.col,
                    format!("invalid slot name `{name}` (expected identifier, e.g. `slot header`)"),
                ));
            }
            let children = parse_optional_children(lines, cursor, expected_indent)?;
            stmts.push(Stmt::Slot {
                name: name.to_owned(),
                children,
                span,
            });
            continue;
        }

        if let Some(expr) = text.strip_prefix("@view ") {
            stmts.push(Stmt::ViewExpr {
                code: expr.trim().to_owned(),
                span,
            });
            continue;
        }

        if let Some(expr) = text.strip_prefix("@children ") {
            stmts.push(Stmt::ChildrenExpr {
                code: expr.trim().to_owned(),
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("state ") {
            let (name, ty, init) = parse_typed_binding("state", rest, span)?;
            stmts.push(Stmt::State {
                name,
                ty,
                init,
                span,
            });
            continue;
        }

        if let Some(rest) = text.strip_prefix("signal ") {
            let (name, expr) = parse_named_binding("signal", rest, span)?;
            stmts.push(Stmt::SignalBind { name, expr, span });
            continue;
        }

        if let Some(rest) = text.strip_prefix("computed ") {
            let (name, expr) = parse_named_binding("computed", rest, span)?;
            stmts.push(Stmt::Computed { name, expr, span });
            continue;
        }

        if let Some(rest) = text.strip_prefix("memo ") {
            let (name, expr) = parse_named_binding("memo", rest, span)?;
            stmts.push(Stmt::Memo { name, expr, span });
            continue;
        }

        if text.starts_with("let ") {
            let trimmed = text.trim().trim_end_matches(';').to_owned();
            stmts.push(Stmt::Let {
                code: trimmed,
                span,
            });
            continue;
        }

        let mut elem = parse_element_header(text, span)?;
        elem.children = parse_optional_children(lines, cursor, expected_indent)?;
        stmts.push(Stmt::Element(elem));
    }

    Ok(stmts)
}

fn parse_optional_children(
    lines: &[LogicalLine],
    cursor: &mut usize,
    parent_indent: usize,
) -> Result<Vec<Stmt>, DslError> {
    if let Some(next) = lines.get(*cursor)
        && next.indent > parent_indent
    {
        return parse_block(lines, cursor, next.indent);
    }
    Ok(Vec::new())
}

fn parse_optional_else(
    lines: &[LogicalLine],
    cursor: &mut usize,
    if_indent: usize,
) -> Result<Vec<Stmt>, DslError> {
    let Some(next) = lines.get(*cursor) else {
        return Ok(Vec::new());
    };
    if next.indent != if_indent {
        return Ok(Vec::new());
    }
    let text = next.text.as_str();
    let span = SpanInfo {
        line: next.line_no,
        col: next.col,
    };

    if text == "else" {
        *cursor += 1;
        return parse_optional_children(lines, cursor, if_indent);
    }
    if let Some(else_if_cond) = text.strip_prefix("else if ") {
        *cursor += 1;
        let then_branch = parse_optional_children(lines, cursor, if_indent)?;
        let else_branch = parse_optional_else(lines, cursor, if_indent)?;
        return Ok(vec![Stmt::If {
            cond: else_if_cond.trim().to_owned(),
            then_branch,
            else_branch,
            span,
        }]);
    }
    Ok(Vec::new())
}

fn parse_optional_reactive_else(
    lines: &[LogicalLine],
    cursor: &mut usize,
    if_indent: usize,
) -> Result<Vec<Stmt>, DslError> {
    let Some(next) = lines.get(*cursor) else {
        return Ok(Vec::new());
    };
    if next.indent != if_indent {
        return Ok(Vec::new());
    }
    let text = next.text.as_str();
    let span = SpanInfo {
        line: next.line_no,
        col: next.col,
    };

    if text == "else" {
        *cursor += 1;
        return parse_optional_children(lines, cursor, if_indent);
    }
    if let Some(else_if_cond) = text.strip_prefix("else if ") {
        *cursor += 1;
        let cond = else_if_cond.trim().to_owned();
        let is_if_let = cond.starts_with("let ");
        let then_branch = parse_optional_children(lines, cursor, if_indent)?;
        let else_branch = parse_optional_reactive_else(lines, cursor, if_indent)?;
        return Ok(vec![Stmt::ReactiveIf {
            cond,
            is_if_let,
            then_branch,
            else_branch,
            span,
        }]);
    }
    Ok(Vec::new())
}

fn parse_optional_empty(
    lines: &[LogicalLine],
    cursor: &mut usize,
    for_indent: usize,
) -> Result<Vec<Stmt>, DslError> {
    let Some(next) = lines.get(*cursor) else {
        return Ok(Vec::new());
    };
    if next.indent == for_indent && next.text == "empty" {
        *cursor += 1;
        return parse_optional_children(lines, cursor, for_indent);
    }
    Ok(Vec::new())
}

fn parse_match_arms(
    lines: &[LogicalLine],
    cursor: &mut usize,
    parent_indent: usize,
    match_span: SpanInfo,
) -> Result<Vec<(String, Vec<Stmt>, SpanInfo)>, DslError> {
    let Some(first) = lines.get(*cursor) else {
        return Err(DslError::new(
            match_span.line,
            match_span.col,
            "`@match` must contain at least one indented arm (`Pattern =>`)",
        ));
    };
    if first.indent <= parent_indent {
        return Err(DslError::new(
            match_span.line,
            match_span.col,
            "`@match` must contain at least one indented arm (`Pattern =>`)",
        ));
    }
    let arm_indent = first.indent;
    let mut arms = Vec::new();
    while *cursor < lines.len() {
        let line = &lines[*cursor];
        if line.indent < arm_indent {
            break;
        }
        if line.indent > arm_indent {
            return Err(DslError::new(
                line.line_no,
                line.col,
                format!("unexpected indentation inside `@match` (expected {arm_indent} spaces)"),
            ));
        }
        let arm_span = SpanInfo {
            line: line.line_no,
            col: line.col,
        };
        let Some((pat_raw, inline_rhs)) = split_top_level_arrow(&line.text) else {
            return Err(DslError::new(
                arm_span.line,
                arm_span.col,
                format!("expected match arm `Pattern =>`, found `{}`", line.text),
            ));
        };
        let pat = pat_raw.trim().to_owned();
        if pat.is_empty() {
            return Err(DslError::new(
                arm_span.line,
                arm_span.col,
                "empty pattern before `=>` in `@match` arm",
            ));
        }
        let inline_trim = inline_rhs.trim();
        *cursor += 1;
        let body = if inline_trim.is_empty() {
            parse_optional_children(lines, cursor, arm_indent)?
        } else {
            let mut elem = parse_element_header(inline_trim, arm_span)?;
            elem.children = parse_optional_children(lines, cursor, arm_indent)?;
            vec![Stmt::Element(elem)]
        };
        arms.push((pat, body, arm_span));
    }
    Ok(arms)
}

fn parse_typed_binding(
    kw: &str,
    rest: &str,
    span: SpanInfo,
) -> Result<(String, Option<String>, String), DslError> {
    let trimmed = rest.trim().trim_end_matches(';');
    let Some(eq_idx) = find_top_level_assign(trimmed) else {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("expected `{kw} name = expr`"),
        ));
    };
    let lhs = trimmed[..eq_idx].trim();
    let rhs = trimmed[eq_idx + 1..].trim();
    if rhs.is_empty() {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("expected initializer expression after `=` in `{kw}`"),
        ));
    }
    let (name, ty) = if let Some((n, t)) = lhs.split_once(':') {
        (n.trim(), Some(t.trim().to_owned()))
    } else {
        (lhs, None)
    };
    if !is_valid_ident(name) || name == "_" {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("invalid `{kw}` binding name `{name}`"),
        ));
    }
    Ok((name.to_owned(), ty, rhs.to_owned()))
}

fn parse_named_binding(kw: &str, rest: &str, span: SpanInfo) -> Result<(String, String), DslError> {
    let trimmed = rest.trim().trim_end_matches(';');
    let Some(eq_idx) = find_top_level_assign(trimmed) else {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("expected `{kw} name = expr`"),
        ));
    };
    let name = trimmed[..eq_idx].trim();
    let rhs = trimmed[eq_idx + 1..].trim();
    if !is_valid_ident(name) || name == "_" {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("invalid `{kw}` binding name `{name}`"),
        ));
    }
    if rhs.is_empty() {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("expected expression after `=` in `{kw} {name}`"),
        ));
    }
    Ok((name.to_owned(), rhs.to_owned()))
}

fn split_top_level_keyword<'a>(s: &'a str, kw: &str) -> Option<(&'a str, &'a str)> {
    let bytes = s.as_bytes();
    let kw_bytes = kw.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = 0_usize;
    while i + kw_bytes.len() <= bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ if depth == 0 && bytes[i..].starts_with(kw_bytes) => {
                return Some((&s[..i], &s[i + kw_bytes.len()..]));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_top_level_arrow(s: &str) -> Option<(&str, &str)> {
    let bytes = s.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = 0_usize;
    while i + 1 < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' if depth == 0 && bytes[i + 1] == b'>' => {
                return Some((&s[..i], &s[i + 2..]));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn parse_element_header(text: &str, span: SpanInfo) -> Result<ElementNode, DslError> {
    let trimmed = text.trim();
    let (tag_part, args_part) = if let Some(paren_idx) = trimmed.find('(') {
        if !trimmed.ends_with(')') {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("expected closing `)` in `{trimmed}`"),
            ));
        }
        (
            trimmed[..paren_idx].trim(),
            Some(&trimmed[paren_idx + 1..trimmed.len() - 1]),
        )
    } else {
        (trimmed, None)
    };

    if !is_valid_tag(tag_part) {
        return Err(DslError::new(
            span.line,
            span.col,
            format!("invalid widget or component name `{tag_part}`"),
        ));
    }

    let mut pos_args = Vec::new();
    let mut props = Vec::new();

    if let Some(inner) = args_part
        && !inner.trim().is_empty()
    {
        for raw_item in split_top_level(inner, ',') {
            let item = raw_item.trim();
            if item.is_empty() {
                continue;
            }
            if let Some(eq_idx) = find_top_level_assign(item) {
                let lhs = item[..eq_idx].trim();
                let rhs = item[eq_idx + 1..].trim();
                if lhs.is_empty() || rhs.is_empty() {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        format!("malformed property `{item}`"),
                    ));
                }

                // Short event handler: `@click = count.set(0)` or `@hover(h) = hovered.set(h)`.
                if let Some(ev_lhs) = lhs.strip_prefix('@') {
                    let (ev_name, params) = parse_event_lhs(ev_lhs, span)?;
                    props.push(Prop {
                        name: ev_name,
                        kind: PropKind::EventShort {
                            params,
                            body: rhs.to_owned(),
                        },
                        span,
                    });
                } else if !is_valid_ident(lhs) {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        format!("invalid property name `{lhs}`"),
                    ));
                } else if let Some(reactive_expr) = rhs.strip_prefix('@') {
                    let expr = reactive_expr.trim();
                    if expr.is_empty() {
                        return Err(DslError::new(
                            span.line,
                            span.col,
                            format!("expected reactive expression after `@` for `{lhs}`"),
                        ));
                    }
                    props.push(Prop {
                        name: lhs.to_owned(),
                        kind: PropKind::Reactive(expr.to_owned()),
                        span,
                    });
                } else {
                    props.push(Prop {
                        name: lhs.to_owned(),
                        kind: PropKind::Static(parse_value(rhs, span)?),
                        span,
                    });
                }
            } else if let Some(reactive_pos) = item.strip_prefix('@') {
                let expr = reactive_pos.trim();
                if expr.is_empty() {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "expected reactive expression after `@`",
                    ));
                }
                pos_args.push(ArgExpr::Reactive(expr.to_owned()));
            } else {
                pos_args.push(ArgExpr::Static(parse_value(item, span)?));
            }
        }
    }

    Ok(ElementNode {
        tag: tag_part.to_owned(),
        pos_args,
        props,
        children: Vec::new(),
        span,
    })
}

fn parse_event_lhs(raw: &str, span: SpanInfo) -> Result<(String, Vec<String>), DslError> {
    let trimmed = raw.trim();
    if let Some(open) = trimmed.find('(') {
        if !trimmed.ends_with(')') {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("malformed event handler `@{trimmed}`"),
            ));
        }
        let name = trimmed[..open].trim();
        if !is_valid_ident(name) {
            return Err(DslError::new(
                span.line,
                span.col,
                format!("invalid event name `@{name}`"),
            ));
        }
        let inner = &trimmed[open + 1..trimmed.len() - 1];
        let params: Vec<String> = inner
            .split(',')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        Ok((name.to_owned(), params))
    } else if is_valid_ident(trimmed) {
        Ok((trimmed.to_owned(), Vec::new()))
    } else {
        Err(DslError::new(
            span.line,
            span.col,
            format!("invalid event name `@{trimmed}`"),
        ))
    }
}

/// Parses a static value expression (`"text"`, `#fff`, `5px`, `100%`, `(8px, 16px)`, `true`, or Rust expr).
pub fn parse_value(raw: &str, span: SpanInfo) -> Result<Value, DslError> {
    let s = raw.trim();
    if s.is_empty() {
        return Err(DslError::new(span.line, span.col, "empty value"));
    }

    // Quoted string literal (`"Some text"`).
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') && is_single_string_literal(s) {
        return Ok(Value::StringLit(unescape_string(&s[1..s.len() - 1], span)?));
    }

    // Unquoted hex color (`#fff`, `#1e293b`, `#3b82f6cc`).
    if s.starts_with('#') && !s.contains(char::is_whitespace) {
        return Ok(Value::HexColor(s.to_owned()));
    }

    // Booleans.
    if s == "true" {
        return Ok(Value::Bool(true));
    }
    if s == "false" {
        return Ok(Value::Bool(false));
    }

    // Tuple `(a, b, ...)`.
    if s.starts_with('(') && s.ends_with(')') && is_single_balanced_group(s, b'(', b')') {
        let inner = &s[1..s.len() - 1];
        let parts = split_top_level(inner, ',');
        if parts.len() >= 2 {
            let mut vals = Vec::with_capacity(parts.len());
            for part in parts {
                if !part.trim().is_empty() {
                    vals.push(parse_value(part, span)?);
                }
            }
            return Ok(Value::Tuple(vals));
        }
    }

    // Pixel length (`5px`, `12.5px`, `-4px`, or `5.px`).
    if let Some(num_str) = s.strip_suffix(".px").or_else(|| s.strip_suffix("px"))
        && let Ok(n) = num_str.parse::<f64>()
    {
        return Ok(Value::Px(n));
    }

    // Percentage (`100%`, `50.5%`).
    if let Some(num_str) = s.strip_suffix('%')
        && let Ok(n) = num_str.parse::<f64>()
    {
        return Ok(Value::Percent(n));
    }

    // Plain integer literal (`12`, `-4`, `10_000`) — kept unsuffixed for Rust type inference.
    let no_underscores = s.replace('_', "");
    if !no_underscores.is_empty()
        && !no_underscores.contains('.')
        && let Ok(i) = no_underscores.parse::<i64>()
    {
        return Ok(Value::Int(i));
    }

    // Plain float literal (`0.85`, `12.5`).
    if let Ok(n) = no_underscores.parse::<f64>() {
        return Ok(Value::Number(n));
    }

    // Plain identifier (`center`, `primary`, `save`).
    if is_valid_ident(s) {
        return Ok(Value::Ident(s.to_owned()));
    }

    // Fallback: arbitrary Rust expression (`theme.get().text`, `0..100`, `move || ...`, `oklch(...)`).
    Ok(Value::RustExpr(s.to_owned()))
}

pub(crate) fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_tag(s: &str) -> bool {
    !s.is_empty() && s.split("::").all(is_valid_ident)
}

fn is_single_string_literal(s: &str) -> bool {
    let bytes = s.as_bytes();
    let mut i = 1_usize;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'"' {
            return false;
        }
        i += 1;
    }
    true
}

pub(crate) fn is_single_balanced_group(s: &str, open: u8, close: u8) -> bool {
    let bytes = s.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = 0_usize;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if bytes[i] == b'"' {
            in_str = true;
        } else if bytes[i] == open {
            depth += 1;
        } else if bytes[i] == close {
            depth -= 1;
            if depth == 0 && i + 1 < bytes.len() {
                return false;
            }
        }
        i += 1;
    }
    depth == 0
}

fn unescape_string(inner: &str, span: SpanInfo) -> Result<String, DslError> {
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        format!("unknown string escape `\\{other}`"),
                    ));
                }
                None => {
                    return Err(DslError::new(
                        span.line,
                        span.col,
                        "trailing backslash in string literal",
                    ));
                }
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

/// Splits `s` on `delim` only at nesting depth 0 (outside `()`, `[]`, `{}`, `"..."`).
pub(crate) fn split_top_level(s: &str, delim: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut start = 0_usize;
    let bytes = s.as_bytes();
    let mut i = 0_usize;

    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b if depth == 0 && b == delim as u8 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&s[start..]);
    parts
}

/// Finds a top-level `=` assignment operator (ignoring `==`, `!=`, `<=`, `>=`, `=>`, and `=` inside `{...}`/`(...)`).
pub(crate) fn find_top_level_assign(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0_i32;
    let mut in_str = false;
    let mut i = 0_usize;

    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b'=' if depth == 0 => {
                let prev = i.checked_sub(1).map(|p| bytes[p]);
                let next = bytes.get(i + 1).copied();
                let is_op = matches!(prev, Some(b'=' | b'!' | b'<' | b'>'))
                    || matches!(next, Some(b'=' | b'>'));
                if !is_op {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}
