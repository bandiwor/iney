//! Recursive-descent parser for ICU/Fluent-inspired message templates.

use crate::format::RelativeStyle;
use crate::plural::{PluralCategory, PluralKind};

use super::{BranchIndex, MessageNode, MessageParseError, VarFormat};

const MAX_TEMPLATE_BYTES: usize = 64 * 1024;
const MAX_AST_DEPTH: usize = 16;
const MAX_AST_NODES: usize = 4_096;

pub(super) fn parse_template_nodes(source: &str) -> Result<Vec<MessageNode>, MessageParseError> {
    if source.len() > MAX_TEMPLATE_BYTES {
        return Err(MessageParseError {
            offset: MAX_TEMPLATE_BYTES,
            message: format!(
                "message template exceeds maximum length ({} > {MAX_TEMPLATE_BYTES} bytes)",
                source.len()
            ),
        });
    }
    let mut parser = Parser::new(source);
    let nodes = parser.parse_nodes(false, false)?;
    if !parser.is_eof() {
        return Err(parser.err("unexpected closing '}'"));
    }
    Ok(nodes)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    node_count: usize,
}

impl<'a> Parser<'a> {
    const fn new(src: &'a str) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
            node_count: 0,
        }
    }

    fn count_node(&mut self) -> Result<(), MessageParseError> {
        self.node_count += 1;
        if self.node_count > MAX_AST_NODES {
            return Err(self.err(format!(
                "message template exceeds maximum AST node budget ({MAX_AST_NODES})"
            )));
        }
        Ok(())
    }

    const fn is_eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
    }

    fn err(&self, msg: impl Into<String>) -> MessageParseError {
        MessageParseError {
            offset: self.pos,
            message: msg.into(),
        }
    }

    fn parse_nodes(
        &mut self,
        stop_at_brace: bool,
        in_plural: bool,
    ) -> Result<Vec<MessageNode>, MessageParseError> {
        let mut nodes = Vec::new();
        let mut lit = String::new();

        let flush_lit = |buf: &mut String, out: &mut Vec<MessageNode>| {
            if !buf.is_empty() {
                out.push(MessageNode::Literal(std::mem::take(buf)));
            }
        };

        while let Some(ch) = self.peek() {
            match ch {
                '\\' => {
                    self.bump();
                    if let Some(esc) = self.bump() {
                        lit.push(esc);
                    } else {
                        lit.push('\\');
                    }
                }
                '{' => {
                    // `{{` escapes a literal `{`.
                    if self.rest().starts_with("{{") {
                        self.pos += 2;
                        lit.push('{');
                        continue;
                    }
                    if !lit.is_empty() {
                        self.count_node()?;
                        flush_lit(&mut lit, &mut nodes);
                    }
                    let node = self.parse_placeholder(in_plural)?;
                    self.count_node()?;
                    nodes.push(node);
                }
                '}' => {
                    if !stop_at_brace && self.rest().starts_with("}}") {
                        self.pos += 2;
                        lit.push('}');
                        continue;
                    }
                    if stop_at_brace {
                        break;
                    }
                    return Err(self.err("unmatched closing '}'"));
                }
                '#' if in_plural => {
                    if !lit.is_empty() {
                        self.count_node()?;
                        flush_lit(&mut lit, &mut nodes);
                    }
                    self.bump();
                    self.count_node()?;
                    nodes.push(MessageNode::Hash);
                }
                _ => {
                    self.bump();
                    lit.push(ch);
                }
            }
        }

        if !lit.is_empty() {
            self.count_node()?;
            flush_lit(&mut lit, &mut nodes);
        }
        Ok(nodes)
    }

    fn parse_placeholder(&mut self, in_plural: bool) -> Result<MessageNode, MessageParseError> {
        // Consume `{`.
        self.bump();
        self.skip_ws();

        // Term reference: `{@app_name}`
        if self.peek() == Some('@') {
            self.bump();
            let term = self.read_ident()?;
            self.skip_ws();
            if self.bump() != Some('}') {
                return Err(self.err("expected '}' after term reference"));
            }
            return Ok(MessageNode::TermRef(term));
        }

        let name = self.read_ident()?;
        self.skip_ws();

        match self.peek() {
            Some('}') => {
                self.bump();
                Ok(MessageNode::Var {
                    name,
                    format: VarFormat::Plain,
                })
            }
            Some(',') => {
                self.bump();
                self.skip_ws();
                let kind = self.read_ident()?;
                self.skip_ws();

                match kind.as_str() {
                    "number" => {
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Number,
                        })
                    }
                    "percent" => {
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Percent,
                        })
                    }
                    "bytes" => {
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Bytes,
                        })
                    }
                    "relative" => {
                        let style = if self.peek() == Some(',') {
                            self.bump();
                            self.skip_ws();
                            let s = self.read_ident()?;
                            self.skip_ws();
                            if s.eq_ignore_ascii_case("short") {
                                RelativeStyle::Short
                            } else {
                                RelativeStyle::Long
                            }
                        } else {
                            RelativeStyle::Long
                        };
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Relative(style),
                        })
                    }
                    "currency" => {
                        let code = if self.peek() == Some(',') {
                            self.bump();
                            self.skip_ws();
                            let c = self.read_ident()?;
                            self.skip_ws();
                            c
                        } else {
                            String::from("USD")
                        };
                        self.expect_close_brace()?;
                        Ok(MessageNode::Var {
                            name,
                            format: VarFormat::Currency(code),
                        })
                    }
                    "plural" => self.parse_plural(name, PluralKind::Cardinal),
                    "selectordinal" => self.parse_plural(name, PluralKind::Ordinal),
                    "select" => self.parse_select(name, in_plural),
                    other => Err(self.err(format!("unknown placeholder formatter `{other}`"))),
                }
            }
            _ => Err(self.err("expected '}' or ',' in placeholder")),
        }
    }

    fn parse_plural(
        &mut self,
        var: String,
        kind: PluralKind,
    ) -> Result<MessageNode, MessageParseError> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(self.err(format!(
                "message template exceeds maximum nesting depth ({MAX_AST_DEPTH})"
            )));
        }
        if self.bump() != Some(',') {
            return Err(self.err("expected ',' before plural branches"));
        }
        self.skip_ws();

        let mut offset = 0_i64;
        if self.rest().starts_with("offset:") {
            self.pos += "offset:".len();
            self.skip_ws();
            let raw_num = self.read_token_until_ws_or_brace();
            offset = raw_num
                .parse::<i64>()
                .map_err(|_| self.err(format!("invalid plural offset `{raw_num}`")))?;
            self.skip_ws();
        }

        let mut exact = Vec::new();
        let mut branches = Vec::new();
        let mut fallback_idx = None;

        self.depth += 1;
        while !self.is_eof() && self.peek() != Some('}') {
            self.skip_ws();
            if self.peek() == Some('}') {
                break;
            }
            let selector = self.read_token_until_ws_or_brace();
            if selector.is_empty() {
                self.depth -= 1;
                return Err(self.err("expected plural branch selector"));
            }
            self.skip_ws();
            if self.bump() != Some('{') {
                self.depth -= 1;
                return Err(self.err(format!("expected '{{' after plural selector `{selector}`")));
            }
            let body = match self.parse_nodes(true, true) {
                Ok(b) => b,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            if self.bump() != Some('}') {
                self.depth -= 1;
                return Err(self.err("unterminated plural branch body"));
            }
            self.skip_ws();

            if let Some(exact_str) = selector.strip_prefix('=') {
                let n = exact_str.parse::<i64>().map_err(|_| {
                    self.depth -= 1;
                    self.err(format!("invalid exact plural match `{selector}`"))
                })?;
                exact.push((n, body));
            } else if let Some(cat) = PluralCategory::parse(&selector) {
                if cat == PluralCategory::Other {
                    fallback_idx = Some(branches.len());
                }
                branches.push((cat, body));
            } else {
                self.depth -= 1;
                return Err(self.err(format!("invalid plural category `{selector}`")));
            }
        }
        self.depth -= 1;

        self.expect_close_brace()?;
        let fallback_idx = fallback_idx
            .or_else(|| branches.len().checked_sub(1))
            .and_then(BranchIndex::new);

        Ok(MessageNode::Plural {
            var,
            kind,
            offset,
            exact,
            branches,
            fallback_idx,
        })
    }

    fn parse_select(
        &mut self,
        var: String,
        in_plural: bool,
    ) -> Result<MessageNode, MessageParseError> {
        if self.depth >= MAX_AST_DEPTH {
            return Err(self.err(format!(
                "message template exceeds maximum nesting depth ({MAX_AST_DEPTH})"
            )));
        }
        if self.bump() != Some(',') {
            return Err(self.err("expected ',' before select branches"));
        }
        self.skip_ws();

        let mut branches = Vec::new();
        let mut fallback_idx = None;

        self.depth += 1;
        while !self.is_eof() && self.peek() != Some('}') {
            self.skip_ws();
            if self.peek() == Some('}') {
                break;
            }
            let key = self.read_token_until_ws_or_brace();
            if key.is_empty() {
                self.depth -= 1;
                return Err(self.err("expected select branch key"));
            }
            self.skip_ws();
            if self.bump() != Some('{') {
                self.depth -= 1;
                return Err(self.err(format!("expected '{{' after select key `{key}`")));
            }
            let body = match self.parse_nodes(true, in_plural) {
                Ok(b) => b,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            if self.bump() != Some('}') {
                self.depth -= 1;
                return Err(self.err("unterminated select branch body"));
            }
            self.skip_ws();

            if key == "other" {
                fallback_idx = Some(branches.len());
            }
            branches.push((key, body));
        }
        self.depth -= 1;

        self.expect_close_brace()?;
        let fallback_idx = fallback_idx
            .or_else(|| branches.len().checked_sub(1))
            .and_then(BranchIndex::new);

        Ok(MessageNode::Select {
            var,
            branches,
            fallback_idx,
        })
    }

    fn expect_close_brace(&mut self) -> Result<(), MessageParseError> {
        self.skip_ws();
        if self.bump() == Some('}') {
            Ok(())
        } else {
            Err(self.err("expected closing '}'"))
        }
    }

    fn read_ident(&mut self) -> Result<String, MessageParseError> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.') {
                self.pos += ch.len_utf8();
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(self.err("expected identifier"));
        }
        Ok(self.src[start..self.pos].to_owned())
    }

    fn read_token_until_ws_or_brace(&mut self) -> String {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || ch == '{' || ch == '}' {
                break;
            }
            self.pos += ch.len_utf8();
        }
        self.src[start..self.pos].to_owned()
    }
}
