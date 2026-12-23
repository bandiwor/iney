//! Runtime evaluation and formatting of pre-compiled [`MessageNode`] ASTs.

use std::borrow::Cow;

use crate::format::{
    format_bytes, format_currency, format_float, format_int, format_percent, format_relative_time,
};
use crate::locale::LocaleId;
use crate::plural::{PluralCategory, PluralKind, PluralOperands, select_cardinal, select_ordinal};

use super::args::TWO_POW_63;
use super::{ArgValue, Args, BranchIndex, FormatContext, MessageNode, VarFormat};

const MAX_TERM_DEPTH: usize = 8;

pub(super) fn eval_nodes(
    nodes: &[MessageNode],
    ctx: &FormatContext<'_>,
    args: &Args<'_>,
    plural_hash: Option<&str>,
    depth: usize,
    out: &mut String,
) {
    let isolate = ctx.bidi_isolate && ctx.locale.is_rtl();
    for node in nodes {
        match node {
            MessageNode::Literal(s) => out.push_str(s),
            MessageNode::Hash => {
                if let Some(h) = plural_hash {
                    push_maybe_isolated(out, h, isolate);
                } else {
                    out.push('#');
                }
            }
            MessageNode::TermRef(term_key) => {
                if depth < MAX_TERM_DEPTH
                    && let Some(resolver) = ctx.term_resolver
                    && let Some(term_tpl) = resolver(term_key)
                {
                    eval_nodes(&term_tpl.nodes, ctx, args, plural_hash, depth + 1, out);
                } else {
                    out.push('{');
                    out.push('@');
                    out.push_str(term_key);
                    out.push('}');
                }
            }
            MessageNode::Var { name, format } => {
                if let Some(val) = args.get(name) {
                    let formatted = format_arg(ctx.locale, val, format);
                    push_maybe_isolated(out, &formatted, isolate);
                } else {
                    out.push('{');
                    out.push_str(name);
                    out.push('}');
                }
            }
            MessageNode::Plural {
                var,
                kind,
                offset,
                exact,
                branches,
                fallback_idx,
            } => {
                eval_plural(
                    var,
                    *kind,
                    *offset,
                    exact,
                    branches,
                    *fallback_idx,
                    ctx,
                    args,
                    depth,
                    out,
                );
            }
            MessageNode::Select {
                var,
                branches,
                fallback_idx,
            } => {
                let key = args
                    .get(var)
                    .map_or(Cow::Borrowed("other"), ArgValue::as_str);
                let chosen = branches
                    .iter()
                    .find(|(k, _)| k == key.as_ref())
                    .or_else(|| fallback_idx.and_then(|idx| branches.get(idx.get())))
                    .map_or(&[][..], |(_, body)| body.as_slice());
                eval_nodes(chosen, ctx, args, plural_hash, depth, out);
            }
        }
    }
}

fn nodes_contain_hash(nodes: &[MessageNode]) -> bool {
    for node in nodes {
        match node {
            MessageNode::Hash | MessageNode::TermRef(_) => return true,
            MessageNode::Select { branches, .. }
                if branches.iter().any(|(_, b)| nodes_contain_hash(b)) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
fn eval_plural(
    var: &str,
    kind: PluralKind,
    offset: i64,
    exact: &[(i64, Vec<MessageNode>)],
    branches: &[(PluralCategory, Vec<MessageNode>)],
    fallback_idx: Option<BranchIndex>,
    ctx: &FormatContext<'_>,
    args: &Args<'_>,
    depth: usize,
    out: &mut String,
) {
    let raw_val = args.get(var);
    let exact_int = raw_val.and_then(ArgValue::as_exact_i64);

    // Exact value match (`=0`, `=1`, ...) checks the ORIGINAL value before `offset`.
    if let Some(ev) = exact_int
        && let Some((_, body)) = exact.iter().find(|(k, _)| *k == ev)
    {
        if nodes_contain_hash(body) {
            let hash_str = format_int(ctx.locale, ev.saturating_sub(offset));
            eval_nodes(body, ctx, args, Some(&hash_str), depth, out);
        } else {
            eval_nodes(body, ctx, args, None, depth, out);
        }
        return;
    }

    // Adjusted numeric value for CLDR category selection (format `#` lazily only if used!).
    let operands = match raw_val {
        Some(ArgValue::Int(v)) => PluralOperands::from_i64(v.saturating_sub(offset)),
        Some(ArgValue::Uint(v)) => {
            let adj = i128::from(*v) - i128::from(offset);
            if let Ok(iv) = i64::try_from(adj) {
                PluralOperands::from_i64(iv)
            } else if let Ok(uv) = u64::try_from(adj) {
                PluralOperands::from_u64(uv)
            } else {
                PluralOperands::from_f64(adj as f64)
            }
        }
        Some(val) => {
            if offset == 0 {
                val.to_plural_operands()
            } else {
                PluralOperands::from_f64(val.as_f64().unwrap_or(0.0) - offset as f64)
            }
        }
        None => PluralOperands::from_u64(0),
    };

    let cat = match kind {
        PluralKind::Cardinal => ctx
            .custom_cardinal
            .map_or_else(|| select_cardinal(ctx.locale, operands), |f| f(operands)),
        PluralKind::Ordinal => ctx
            .custom_ordinal
            .map_or_else(|| select_ordinal(ctx.locale, operands), |f| f(operands)),
    };

    let chosen = branches
        .iter()
        .find(|(c, _)| *c == cat)
        .or_else(|| fallback_idx.and_then(|idx| branches.get(idx.get())))
        .map_or(&[][..], |(_, body)| body.as_slice());

    if !nodes_contain_hash(chosen) {
        eval_nodes(chosen, ctx, args, None, depth, out);
        return;
    }

    let hash_str = match raw_val {
        Some(ArgValue::Int(v)) => format_int(ctx.locale, v.saturating_sub(offset)),
        Some(ArgValue::Uint(v)) => {
            let adj = i128::from(*v) - i128::from(offset);
            if let Ok(iv) = i64::try_from(adj) {
                format_int(ctx.locale, iv)
            } else if let Ok(uv) = u64::try_from(adj) {
                uv.to_string()
            } else {
                adj.to_string()
            }
        }
        Some(val) => {
            let adj = val.as_f64().unwrap_or(0.0) - offset as f64;
            if adj.is_finite() && adj.fract() == 0.0 && adj >= i64::MIN as f64 && adj < TWO_POW_63 {
                format_int(ctx.locale, adj as i64)
            } else {
                format_float(ctx.locale, adj, 0, 4)
            }
        }
        None => format_int(ctx.locale, 0),
    };
    eval_nodes(chosen, ctx, args, Some(&hash_str), depth, out);
}

fn push_maybe_isolated(out: &mut String, s: &str, isolate: bool) {
    if isolate {
        out.push('\u{2068}'); // Unicode FSI (First Strong Isolate)
        out.push_str(s);
        out.push('\u{2069}'); // Unicode PDI (Pop Directional Isolate)
    } else {
        out.push_str(s);
    }
}

fn format_arg<'a>(locale: &LocaleId, val: &'a ArgValue<'a>, fmt: &VarFormat) -> Cow<'a, str> {
    match fmt {
        VarFormat::Plain => match val {
            ArgValue::Str(s) => Cow::Borrowed(s.as_ref()),
            ArgValue::Int(v) => Cow::Owned(format_int(locale, *v)),
            ArgValue::Uint(v) => Cow::Owned(
                i64::try_from(*v).map_or_else(|_| v.to_string(), |iv| format_int(locale, iv)),
            ),
            ArgValue::Float(v) => Cow::Owned(format_float(locale, *v, 0, 4)),
            ArgValue::Bool(b) => Cow::Borrowed(if *b { "true" } else { "false" }),
        },
        VarFormat::Number => match val {
            ArgValue::Int(v) => Cow::Owned(format_int(locale, *v)),
            ArgValue::Uint(v) => Cow::Owned(
                i64::try_from(*v).map_or_else(|_| v.to_string(), |iv| format_int(locale, iv)),
            ),
            _ => val.as_f64().map_or_else(
                || val.as_str(),
                |f| Cow::Owned(format_float(locale, f, 0, 4)),
            ),
        },
        VarFormat::Percent => val.as_f64().map_or_else(
            || val.as_str(),
            |r| Cow::Owned(format_percent(locale, r, 1)),
        ),
        VarFormat::Bytes => val
            .as_u64()
            .map_or_else(|| val.as_str(), |b| Cow::Owned(format_bytes(locale, b))),
        VarFormat::Currency(code) => val.as_f64().map_or_else(
            || val.as_str(),
            |amt| Cow::Owned(format_currency(locale, amt, code)),
        ),
        VarFormat::Relative(style) => val.as_i64().map_or_else(
            || val.as_str(),
            |secs| Cow::Owned(format_relative_time(locale, secs, *style)),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MessageTemplate, i18n_args};

    #[test]
    fn plural_uint_with_offset_and_two_pow_63_float_preserve_exact_precision() {
        let en = LocaleId::new("en-US");
        let ru = LocaleId::new("ru-RU");
        let ctx_en = FormatContext {
            locale: &en,
            bidi_isolate: false,
            custom_cardinal: None,
            custom_ordinal: None,
            term_resolver: None,
        };
        let ctx_ru = FormatContext {
            locale: &ru,
            bidi_isolate: false,
            custom_cardinal: None,
            custom_ordinal: None,
            term_resolver: None,
        };

        // u64 above 2^53 with offset:1 must NOT lose precision via f64 conversion.
        let tpl_ru = MessageTemplate::parse(
            "{n, plural, offset:1 one {# элемент} few {# элемента} many {# элементов} other {# элемента}}",
        )
        .expect("parse");
        let huge_u64: u64 = 9_007_199_254_740_995; // 2^53 + 3; minus offset 1 => ...994 (`few` in Russian)
        assert_eq!(
            tpl_ru.format(&ctx_ru, &i18n_args!("n" => huge_u64)),
            "9\u{00A0}007\u{00A0}199\u{00A0}254\u{00A0}740\u{00A0}994 элемента"
        );

        // Float 2^63 must NOT saturate to i64::MAX (9,223,372,036,854,775,807).
        let tpl_en = MessageTemplate::parse("{n, plural, one {# item} other {# items}}").unwrap();
        assert_eq!(
            tpl_en.format(&ctx_en, &i18n_args!("n" => TWO_POW_63)),
            "9,223,372,036,854,775,808 items"
        );
    }
}
