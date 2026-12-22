//! AST types for the Sass-style indentation-based `iney-dsl` language.

use std::fmt;

/// Source location inside a `.iney` file for accurate compile-time diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SpanInfo {
    pub line: usize,
    pub col: usize,
}

/// Compile-time error produced while lexing, parsing, or lowering a `.iney` screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DslError {
    pub span: SpanInfo,
    pub message: String,
}

impl DslError {
    pub fn new(line: usize, col: usize, message: impl Into<String>) -> Self {
        Self {
            span: SpanInfo { line, col },
            message: message.into(),
        }
    }
}

impl fmt::Display for DslError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}: {}", self.span.line, self.span.col, self.message)
    }
}

/// Top-level parsed `.iney` document.
#[derive(Debug, Clone, PartialEq)]
pub struct DslFile {
    pub items: Vec<Stmt>,
}

/// Reusable UI component declared directly inside a `.iney` file via `component Name(params...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct ComponentDef {
    pub vis: String,
    pub name: String,
    pub params: String,
    pub body: Vec<Stmt>,
    pub span: SpanInfo,
}

/// A single statement / node inside an indented block.
#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    /// UI widget or custom Rust component (`card(...)`, `button(...)`, `my_widget(...)`).
    Element(ElementNode),
    /// Reactive visibility block: `when <cond>` -> `.visible_when(move || <cond>)`.
    When {
        cond: String,
        children: Vec<Self>,
        span: SpanInfo,
    },
    /// Structural compile-time / mount-time conditional (`if <cond>` / `else`).
    If {
        cond: String,
        then_branch: Vec<Self>,
        else_branch: Vec<Self>,
        span: SpanInfo,
    },
    /// Zero-allocation child loop: `for <pat> in <iter>`.
    For {
        pat: String,
        iter: String,
        children: Vec<Self>,
        span: SpanInfo,
    },
    /// Reactive list binding: `@for <pat> in <iter> [when <guard>]` + optional `empty` fallback.
    ReactiveFor {
        pat: String,
        iter: String,
        guard: Option<String>,
        children: Vec<Self>,
        empty: Vec<Self>,
        span: SpanInfo,
    },
    /// Reactive conditional subtree (`@if <cond>` / `else if` / `else`, including `@if let`).
    ReactiveIf {
        cond: String,
        is_if_let: bool,
        then_branch: Vec<Self>,
        else_branch: Vec<Self>,
        span: SpanInfo,
    },
    /// Reactive pattern-matched subtree (`@match <expr>` with indented `Pat =>` arms).
    ReactiveMatch {
        scrutinee: String,
        arms: Vec<(String, Vec<Self>, SpanInfo)>,
        span: SpanInfo,
    },
    /// Named child slot passed to a custom component: `slot <name>`.
    Slot {
        name: String,
        children: Vec<Self>,
        span: SpanInfo,
    },
    /// Raw Rust expression returning a `View` (or `impl Component`): `@view <expr>`.
    ViewExpr { code: String, span: SpanInfo },
    /// Spread an iterator / `Vec<View>` as children of the enclosing container: `@children <expr>`.
    ChildrenExpr { code: String, span: SpanInfo },
    /// Scoped local Rust binding inside a `.iney` file or component body: `let <pat> = <expr>`.
    Let { code: String, span: SpanInfo },
    /// Reactive local state signal: `state <name>[: <ty>] = <init>`.
    State {
        name: String,
        ty: Option<String>,
        init: String,
        span: SpanInfo,
    },
    /// Bind an existing `Signal<T>` handle into bare read/write DSL sugar: `signal <name> = <expr>`.
    SignalBind {
        name: String,
        expr: String,
        span: SpanInfo,
    },
    /// Zero-cost derived reactive closure: `computed <name> = <expr>`.
    Computed {
        name: String,
        expr: String,
        span: SpanInfo,
    },
    /// Cached derived reactive `Memo<T>`: `memo <name> = <expr>`.
    Memo {
        name: String,
        expr: String,
        span: SpanInfo,
    },
}

/// One UI node (`tag(pos_args..., props...)` + indented `children`).
#[derive(Debug, Clone, PartialEq)]
pub struct ElementNode {
    pub tag: String,
    pub pos_args: Vec<ArgExpr>,
    pub props: Vec<Prop>,
    pub children: Vec<Stmt>,
    pub span: SpanInfo,
}

/// A positional argument passed to a widget (`"Hello"` or `@format!(...)`).
#[derive(Debug, Clone, PartialEq)]
pub enum ArgExpr {
    Static(Value),
    Reactive(String),
}

/// A named property or event handler inside `(...)`.
#[derive(Debug, Clone, PartialEq)]
pub struct Prop {
    pub name: String,
    pub kind: PropKind,
    pub span: SpanInfo,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PropKind {
    /// Static value (`padding = 5px`, `color = #fff`, `on_click = save`).
    Static(Value),
    /// Reactive expression prefixed with `@` (`color = @theme.get().text`).
    Reactive(String),
    /// Short event handler (`@click = count.set(0)` or `@hover(h) = hovered.set(h)`).
    EventShort { params: Vec<String>, body: String },
}

/// Typed compile-time value parsed from a static property or positional argument.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    StringLit(String),
    Px(f64),
    Percent(f64),
    Int(i64),
    Number(f64),
    HexColor(String),
    Bool(bool),
    Ident(String),
    Tuple(Vec<Self>),
    RustExpr(String),
}
