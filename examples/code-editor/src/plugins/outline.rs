//! Document Symbol Outline IDE plugin extracting navigable symbols across Rust, C/C++, `.iney`,
//! JSON, and TOML files.

use iney::prelude::*;

use super::{IdePlugin, PluginMeta};

pub const PLUGIN_ID: &str = "document-outline";

/// One extracted outline symbol (function, struct, enum, `.iney` tag, TOML section, JSON key).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineSymbol {
    pub name: String,
    pub kind: &'static str,
    /// 0-based line index in the buffer.
    pub line: usize,
}

/// Live symbol outline plugin driving the sidebar Document Outline view.
pub struct OutlinePlugin;

impl IdePlugin for OutlinePlugin {
    fn meta(&self) -> PluginMeta {
        PluginMeta {
            id: PLUGIN_ID,
            name_key: "plugins.outline_name",
            desc_key: "plugins.outline_desc",
            icon: Icon::Symbols,
            default_enabled: true,
        }
    }

    fn outline(&self, text: &str, lang: SyntaxLanguage) -> Vec<OutlineSymbol> {
        extract_symbols(text, lang)
    }
}

/// Extracts navigable structural symbols for the IDE Outline sidebar.
pub fn extract_symbols(text: &str, lang: SyntaxLanguage) -> Vec<OutlineSymbol> {
    let mut out = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        match lang {
            SyntaxLanguage::Rust => {
                let rest = trimmed
                    .strip_prefix("pub(crate) ")
                    .or_else(|| trimmed.strip_prefix("pub(super) "))
                    .or_else(|| trimmed.strip_prefix("pub "))
                    .unwrap_or(trimmed);
                let rest = rest
                    .strip_prefix("async ")
                    .or_else(|| rest.strip_prefix("const "))
                    .unwrap_or(rest);
                for (kw, kind) in [
                    ("fn ", "fn"),
                    ("struct ", "struct"),
                    ("enum ", "enum"),
                    ("trait ", "trait"),
                    ("impl ", "impl"),
                    ("mod ", "mod"),
                    ("type ", "type"),
                ] {
                    if let Some(after) = rest.strip_prefix(kw) {
                        let name: String = after
                            .chars()
                            .take_while(|c| {
                                c.is_alphanumeric() || matches!(c, '_' | '<' | '>' | ':')
                            })
                            .collect();
                        if !name.is_empty() {
                            out.push(OutlineSymbol {
                                name,
                                kind,
                                line: line_idx,
                            });
                        }
                        break;
                    }
                }
            }
            SyntaxLanguage::C => {
                if let Some(sym) = extract_c_symbol(raw_line, trimmed, line_idx) {
                    out.push(sym);
                }
            }
            SyntaxLanguage::Iney => {
                if !trimmed.starts_with("//") && !trimmed.contains(':') {
                    let indent = raw_line.len() - raw_line.trim_start().len();
                    if indent <= 4 {
                        let tag: String = trimmed
                            .chars()
                            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '@'))
                            .collect();
                        if !tag.is_empty() {
                            out.push(OutlineSymbol {
                                name: trimmed.chars().take(34).collect(),
                                kind: "tag",
                                line: line_idx,
                            });
                        }
                    }
                }
            }
            SyntaxLanguage::Json => {
                if let Some(after_q) = trimmed.strip_prefix('"')
                    && let Some((key, rest)) = after_q.split_once('"')
                    && rest.trim_start().starts_with(':')
                {
                    let indent = raw_line.len() - raw_line.trim_start().len();
                    if indent <= 2 {
                        out.push(OutlineSymbol {
                            name: key.to_owned(),
                            kind: "key",
                            line: line_idx,
                        });
                    }
                }
            }
            SyntaxLanguage::Toml => {
                if trimmed.starts_with('[') && trimmed.ends_with(']') {
                    out.push(OutlineSymbol {
                        name: trimmed.trim_matches(['[', ']']).to_owned(),
                        kind: "sec",
                        line: line_idx,
                    });
                }
            }
            SyntaxLanguage::Plain => {}
        }
    }
    out
}

fn extract_c_symbol(raw_line: &str, trimmed: &str, line_idx: usize) -> Option<OutlineSymbol> {
    if trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*') {
        return None;
    }
    if let Some(after_hash) = trimmed.strip_prefix('#') {
        let rest = after_hash.trim_start();
        if let Some(after_def) = rest.strip_prefix("define ") {
            let name: String = after_def
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some(OutlineSymbol {
                    name,
                    kind: "def",
                    line: line_idx,
                });
            }
        }
        return None;
    }
    let rest = trimmed.strip_prefix("typedef ").unwrap_or(trimmed);
    for (kw, kind) in [
        ("struct ", "struct"),
        ("enum ", "enum"),
        ("union ", "union"),
    ] {
        if let Some(after) = rest.strip_prefix(kw) {
            let name: String = after
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() && (trimmed.contains('{') || trimmed.ends_with(';')) {
                return Some(OutlineSymbol {
                    name,
                    kind,
                    line: line_idx,
                });
            }
        }
    }
    if !raw_line.starts_with(' ')
        && !raw_line.starts_with('\t')
        && let Some(paren) = trimmed.find('(')
    {
        let before = trimmed[..paren].trim_end();
        let name: String = before
            .chars()
            .rev()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect::<String>()
            .chars()
            .rev()
            .collect();
        let has_prefix = before.len() > name.len();
        if has_prefix
            && !name.is_empty()
            && !matches!(
                name.as_str(),
                "if" | "for" | "while" | "switch" | "return" | "sizeof"
            )
            && (trimmed.ends_with('{') || trimmed.ends_with(';') || trimmed.ends_with(')'))
        {
            return Some(OutlineSymbol {
                name,
                kind: "fn",
                line: line_idx,
            });
        }
    }
    None
}
