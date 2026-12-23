//! Authoritative `.iney` UI DSL catalog synchronized with `crates/iney-dsl`.
//!
//! Supplies metadata for completion, hover documentation, signature help, semantic
//! highlighting, and diagnostics: tags, properties, enum values, bare flags, short
//! events, Sass `$theme` tokens, keywords/directives, and vector `Icon` variants.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Tag category (pure `iney-core` vs themed `iney-ui`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagCategory {
    Core,
    Ui,
}

/// Specification of a named property (`key = value`).
#[derive(Debug, Clone, Copy)]
pub struct PropSpec {
    pub name: &'static str,
    pub value_type: &'static str,
    pub supports_reactive: bool,
    pub is_color: bool,
    pub enum_values: &'static [(&'static str, &'static str)],
    pub summary: &'static str,
    pub snippet: &'static str,
}

/// Specification of a positional argument for signature help.
#[derive(Debug, Clone, Copy)]
pub struct ParamDoc {
    pub label: &'static str,
    pub doc: &'static str,
}

/// Specification of a built-in `.iney` element tag.
#[derive(Debug, Clone, Copy)]
pub struct TagSpec {
    pub name: &'static str,
    pub category: TagCategory,
    pub signature: &'static str,
    pub summary: &'static str,
    pub example: &'static str,
    pub snippet: &'static str,
    pub accepts_children: bool,
    pub first_arg_is_icon: bool,
    pub pos_params: &'static [ParamDoc],
    pub specific_props: &'static [PropSpec],
    pub extra_flags: &'static [&'static str],
    pub extra_events: &'static [EventSpec],
}

/// Specification of a bare boolean flag inside `tag(..., flag)`.
#[derive(Debug, Clone, Copy)]
pub struct FlagSpec {
    pub name: &'static str,
    pub expansion: &'static str,
    pub summary: &'static str,
}

/// Specification of a short `@event` handler.
#[derive(Debug, Clone, Copy)]
pub struct EventSpec {
    pub name: &'static str,
    pub signature: &'static str,
    pub summary: &'static str,
    pub snippet: &'static str,
}

/// Specification of a Sass `$theme` token.
#[derive(Debug, Clone, Copy)]
pub struct ThemeTokenSpec {
    pub name: &'static str,
    pub rust_type: &'static str,
    pub expansion: &'static str,
    pub summary: &'static str,
    pub is_color: bool,
}

/// Specification of a DSL keyword or `@directive`.
#[derive(Debug, Clone, Copy)]
pub struct KeywordSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub snippet: &'static str,
    pub is_directive: bool,
}

/// Specification of a pure-vector `iney_ui::Icon` variant.
#[derive(Debug, Clone, Copy)]
pub struct IconSpec {
    pub name: &'static str,
    pub summary: &'static str,
}

// =========================================================================
// Enum value tables
// =========================================================================

pub const ALIGN_VALUES: &[(&str, &str)] = &[
    (
        "start",
        "Align children to the cross-axis start (`Align::Start`).",
    ),
    (
        "center",
        "Center children on the cross axis (`Align::Center`).",
    ),
    (
        "end",
        "Align children to the cross-axis end (`Align::End`).",
    ),
    (
        "stretch",
        "Stretch children across the cross axis (`Align::Stretch`).",
    ),
];

pub const JUSTIFY_VALUES: &[(&str, &str)] = &[
    (
        "start",
        "Pack children at main-axis start (`Justify::Start`).",
    ),
    (
        "center",
        "Center children along main axis (`Justify::Center`).",
    ),
    ("end", "Pack children at main-axis end (`Justify::End`)."),
    (
        "between",
        "Distribute remaining space between children (`Justify::SpaceBetween`).",
    ),
    (
        "space_between",
        "Alias for `between` (`Justify::SpaceBetween`).",
    ),
    (
        "around",
        "Distribute space around each child (`Justify::SpaceAround`).",
    ),
    (
        "space_around",
        "Alias for `around` (`Justify::SpaceAround`).",
    ),
    (
        "evenly",
        "Distribute equal space everywhere (`Justify::SpaceEvenly`).",
    ),
    (
        "space_evenly",
        "Alias for `evenly` (`Justify::SpaceEvenly`).",
    ),
];

pub const OVERFLOW_VALUES: &[(&str, &str)] = &[
    (
        "visible",
        "Allow content to overflow bounds (`Overflow::Visible`).",
    ),
    ("clip", "Clip overflowing content (`Overflow::Clip`)."),
    ("hidden", "Alias for `clip` (`Overflow::Clip`)."),
    (
        "scroll_y",
        "Vertical scroll viewport (`Overflow::ScrollY`).",
    ),
    (
        "scroll_x",
        "Horizontal scroll viewport (`Overflow::ScrollX`).",
    ),
    (
        "scroll",
        "Bidirectional scroll viewport (`Overflow::ScrollBoth`).",
    ),
    (
        "scroll_both",
        "Alias for `scroll` (`Overflow::ScrollBoth`).",
    ),
];

pub const CURSOR_VALUES: &[(&str, &str)] = &[
    ("default", "Default OS pointer (`CursorShape::Default`)."),
    (
        "pointer",
        "Interactive pointing hand (`CursorShape::Pointer`).",
    ),
    (
        "text",
        "I-beam text selection cursor (`CursorShape::Text`).",
    ),
    ("grab", "Open hand drag cursor (`CursorShape::Grab`)."),
    (
        "grabbing",
        "Closed hand dragging cursor (`CursorShape::Grabbing`).",
    ),
    (
        "ew_resize",
        "Horizontal resize cursor (`CursorShape::EwResize`).",
    ),
    (
        "ns_resize",
        "Vertical resize cursor (`CursorShape::NsResize`).",
    ),
    (
        "nwse_resize",
        "Diagonal NW-SE resize cursor (`CursorShape::NwseResize`).",
    ),
    (
        "nesw_resize",
        "Diagonal NE-SW resize cursor (`CursorShape::NeswResize`).",
    ),
    ("move", "Move / pan cursor (`CursorShape::Move`)."),
    (
        "not_allowed",
        "Disabled / forbidden cursor (`CursorShape::NotAllowed`).",
    ),
    ("wait", "Busy / loading cursor (`CursorShape::Wait`)."),
];

pub const TEXT_WRAP_VALUES: &[(&str, &str)] = &[
    (
        "wrap",
        "Standard multi-line word wrapping (`TextWrap::Wrap`).",
    ),
    (
        "nowrap",
        "Single line without wrapping (`TextWrap::NoWrap`).",
    ),
    (
        "balance",
        "Balanced multi-line headings (`TextWrap::Balance`).",
    ),
    (
        "pretty",
        "Orphan-avoiding paragraph wrapping (`TextWrap::Pretty`).",
    ),
    (
        "ellipsis",
        "Single line truncated with `…` (`TextWrap::Ellipsis`).",
    ),
];

pub const TEXT_ALIGN_VALUES: &[(&str, &str)] = &[
    ("start", "Leading edge alignment (`TextAlign::Start`)."),
    ("left", "Alias for `start` (`TextAlign::Start`)."),
    ("center", "Centered text lines (`TextAlign::Center`)."),
    ("end", "Trailing edge alignment (`TextAlign::End`)."),
    ("right", "Alias for `end` (`TextAlign::End`)."),
];

pub const ROLE_VALUES: &[(&str, &str)] = &[
    ("button", "Interactive button (`Role::Button`)."),
    ("link", "Hyperlink (`Role::Link`)."),
    ("dialog", "Modal dialog (`Role::Dialog`)."),
    ("alert_dialog", "Alert dialog (`Role::AlertDialog`)."),
    ("menu", "Menu container (`Role::Menu`)."),
    ("menu_item", "Item inside a menu (`Role::MenuItem`)."),
    ("list", "List container (`Role::List`)."),
    ("list_item", "Item inside a list (`Role::ListItem`)."),
    ("tab", "Tab button (`Role::Tab`)."),
    ("tab_list", "Tab strip container (`Role::TabList`)."),
    ("tab_panel", "Content panel for a tab (`Role::TabPanel`)."),
    ("tooltip", "Floating tooltip (`Role::Tooltip`)."),
    ("header", "Header landmark (`Role::Header`)."),
    ("footer", "Footer landmark (`Role::Footer`)."),
    ("navigation", "Navigation landmark (`Role::Navigation`)."),
    ("main", "Main content landmark (`Role::Main`)."),
    ("tree", "Hierarchical tree (`Role::Tree`)."),
    ("tree_item", "Node inside a tree (`Role::TreeItem`)."),
    ("text_input", "Editable text input (`Role::TextInput`)."),
    ("checkbox", "Checkbox control (`Role::Checkbox`)."),
    ("switch", "Toggle switch control (`Role::Switch`)."),
    ("slider", "Range slider control (`Role::Slider`)."),
    ("progress_bar", "Progress indicator (`Role::ProgressBar`)."),
    ("image", "Image graphic (`Role::Image`)."),
    ("video", "Video media (`Role::Video`)."),
    ("table", "Data table (`Role::Table`)."),
    ("separator", "Visual divider (`Role::Separator`)."),
    ("generic", "Generic container (`Role::Generic`)."),
];

pub const PLACEMENT_VALUES: &[(&str, &str)] = &[
    ("top", "Above anchor (`AnchorPlacement::Top`)."),
    (
        "top_start",
        "Above anchor, start-aligned (`AnchorPlacement::TopStart`).",
    ),
    (
        "top_end",
        "Above anchor, end-aligned (`AnchorPlacement::TopEnd`).",
    ),
    ("bottom", "Below anchor (`AnchorPlacement::Bottom`)."),
    (
        "bottom_start",
        "Below anchor, start-aligned (`AnchorPlacement::BottomStart`).",
    ),
    (
        "bottom_end",
        "Below anchor, end-aligned (`AnchorPlacement::BottomEnd`).",
    ),
    ("left", "Left of anchor (`AnchorPlacement::Left`)."),
    (
        "left_start",
        "Left of anchor, top-aligned (`AnchorPlacement::LeftStart`).",
    ),
    ("right", "Right of anchor (`AnchorPlacement::Right`)."),
    (
        "right_start",
        "Right of anchor, top-aligned (`AnchorPlacement::RightStart`).",
    ),
];

pub const BUTTON_VARIANT_VALUES: &[(&str, &str)] = &[
    (
        "primary",
        "Accent-filled primary action (`ButtonVariant::Primary`).",
    ),
    (
        "secondary",
        "Subtle bordered surface button (`ButtonVariant::Secondary`).",
    ),
    (
        "ghost",
        "Transparent hover-surface button (`ButtonVariant::Ghost`).",
    ),
    (
        "danger",
        "Destructive action button (`ButtonVariant::Danger`).",
    ),
];

pub const BUTTON_SIZE_VALUES: &[(&str, &str)] = &[
    ("sm", "Compact button metrics (`ButtonSize::Sm`)."),
    ("md", "Standard button metrics (`ButtonSize::Md`)."),
    ("lg", "Large button metrics (`ButtonSize::Lg`)."),
];

pub const ORIENTATION_VALUES: &[(&str, &str)] = &[
    (
        "horizontal",
        "Side-by-side left/right panes (`SplitOrientation::Horizontal`).",
    ),
    ("h", "Shorthand for `horizontal`."),
    (
        "vertical",
        "Stacked top/bottom panes (`SplitOrientation::Vertical`).",
    ),
    ("v", "Shorthand for `vertical`."),
];

pub const WEIGHT_VALUES: &[(&str, &str)] = &[
    ("normal", "Regular font weight (`400`)."),
    ("medium", "Medium font weight (`500`)."),
    ("semibold", "Semibold font weight (`600`)."),
    ("bold", "Bold font weight (`700`)."),
    ("400", "Regular (`400`)."),
    ("500", "Medium (`500`)."),
    ("600", "Semibold (`600`)."),
    ("700", "Bold (`700`)."),
];

pub const BOOL_VALUES: &[(&str, &str)] = &[
    ("true", "Boolean literal `true`."),
    ("false", "Boolean literal `false`."),
];

// =========================================================================
// Theme `$tokens`
// =========================================================================

pub const THEME_TOKENS: &[ThemeTokenSpec] = &[
    ThemeTokenSpec {
        name: "bg",
        rust_type: "Color",
        expansion: "__theme.get().bg",
        summary: "Primary window/canvas background color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "surface",
        rust_type: "Color",
        expansion: "__theme.get().surface",
        summary: "Panel, sidebar, and bar surface color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "surface_elevated",
        rust_type: "Color",
        expansion: "__theme.get().surface_elevated",
        summary: "Elevated card, popup, and floating surface color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "surface_hover",
        rust_type: "Color",
        expansion: "__theme.get().surface_hover",
        summary: "Interactive element hover fill color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "surface_active",
        rust_type: "Color",
        expansion: "__theme.get().surface_active",
        summary: "Interactive element pressed/active fill color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "border",
        rust_type: "Color",
        expansion: "__theme.get().border",
        summary: "Standard control and input border color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "border_subtle",
        rust_type: "Color",
        expansion: "__theme.get().border_subtle",
        summary: "Subtle hairline divider and chrome border color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "text",
        rust_type: "Color",
        expansion: "__theme.get().text",
        summary: "Primary foreground text and icon ink.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "text_muted",
        rust_type: "Color",
        expansion: "__theme.get().text_muted",
        summary: "Secondary / muted foreground text and icon ink.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "accent",
        rust_type: "Color",
        expansion: "__theme.get().accent",
        summary: "Primary brand accent color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "accent_hover",
        rust_type: "Color",
        expansion: "__theme.get().accent_hover",
        summary: "Hovered accent button/control fill.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "accent_fg",
        rust_type: "Color",
        expansion: "__theme.get().accent_fg",
        summary: "Contrasting foreground ink on top of `$accent`.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "focus_ring",
        rust_type: "Color",
        expansion: "__theme.get().focus_ring",
        summary: "Keyboard focus outline ring color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "danger",
        rust_type: "Color",
        expansion: "__theme.get().danger",
        summary: "Error / destructive action color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "danger_fg",
        rust_type: "Color",
        expansion: "__theme.get().danger_fg",
        summary: "Contrasting foreground ink on top of `$danger`.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "success",
        rust_type: "Color",
        expansion: "__theme.get().success",
        summary: "Positive / success status color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "success_fg",
        rust_type: "Color",
        expansion: "__theme.get().success_fg",
        summary: "Contrasting foreground ink on top of `$success`.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "warning",
        rust_type: "Color",
        expansion: "__theme.get().warning",
        summary: "Warning / caution status color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "scrim",
        rust_type: "Color",
        expansion: "__theme.get().scrim",
        summary: "Modal backdrop scrim color.",
        is_color: true,
    },
    ThemeTokenSpec {
        name: "radius_sm",
        rust_type: "f32",
        expansion: "__theme.get().radius_sm",
        summary: "Small corner radius in logical pixels.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "radius_md",
        rust_type: "f32",
        expansion: "__theme.get().radius_md",
        summary: "Medium corner radius in logical pixels.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "radius_lg",
        rust_type: "f32",
        expansion: "__theme.get().radius_lg",
        summary: "Large corner radius in logical pixels.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "is_dark",
        rust_type: "bool",
        expansion: "matches!(__theme.get().scheme, ColorScheme::Dark)",
        summary: "`true` when the active theme uses `ColorScheme::Dark`.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "is_light",
        rust_type: "bool",
        expansion: "matches!(__theme.get().scheme, ColorScheme::Light)",
        summary: "`true` when the active theme uses `ColorScheme::Light`.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "high_contrast",
        rust_type: "bool",
        expansion: "__theme.get().high_contrast",
        summary: "`true` when high-contrast accessibility mode is enabled.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "reduced_motion",
        rust_type: "bool",
        expansion: "__theme.get().reduced_motion",
        summary: "`true` when reduced-motion accessibility preference is active.",
        is_color: false,
    },
    ThemeTokenSpec {
        name: "scheme",
        rust_type: "ColorScheme",
        expansion: "__theme.get().scheme",
        summary: "Active `ColorScheme` (`Dark` or `Light`).",
        is_color: false,
    },
];

// =========================================================================
// Bare boolean flags
// =========================================================================

pub const BARE_FLAGS: &[FlagSpec] = &[
    FlagSpec {
        name: "center",
        expansion: ".align_center().justify_center()",
        summary: "Center children along both axes.",
    },
    FlagSpec {
        name: "grow",
        expansion: ".flex_grow(1.0)",
        summary: "Expand element to fill remaining flex space (`flex_grow = 1.0`).",
    },
    FlagSpec {
        name: "clip",
        expansion: ".clip()",
        summary: "Clip overflowing child visuals to element bounds.",
    },
    FlagSpec {
        name: "wrap",
        expansion: ".flex_wrap()",
        summary: "Wrap flex children onto multiple lines.",
    },
    FlagSpec {
        name: "full",
        expansion: ".w_full().h_full()",
        summary: "Set both width and height to `100%`.",
    },
    FlagSpec {
        name: "w_full",
        expansion: ".w_full()",
        summary: "Set width to `100%`.",
    },
    FlagSpec {
        name: "h_full",
        expansion: ".h_full()",
        summary: "Set height to `100%`.",
    },
    FlagSpec {
        name: "inert",
        expansion: ".inert(true)",
        summary: "Exclude node and subtree from pointer/focus hit-testing.",
    },
    FlagSpec {
        name: "mono",
        expansion: ".font_family(\"monospace\")",
        summary: "Render text using the monospace font family.",
    },
    FlagSpec {
        name: "trim",
        expansion: ".trim_text_box()",
        summary: "Optically trim leading/cap-height text metrics for crisp vertical centering.",
    },
    FlagSpec {
        name: "nowrap",
        expansion: ".text_wrap(TextWrap::NoWrap)",
        summary: "Keep text on a single line without wrapping.",
    },
    FlagSpec {
        name: "ellipsis",
        expansion: ".text_wrap(TextWrap::Ellipsis)",
        summary: "Truncate single-line overflowing text with an ellipsis (`…`).",
    },
    FlagSpec {
        name: "balance",
        expansion: ".text_wrap(TextWrap::Balance)",
        summary: "Balance line widths for multi-line headings.",
    },
    FlagSpec {
        name: "bold",
        expansion: ".font_weight(700)",
        summary: "Bold font weight (`700`).",
    },
    FlagSpec {
        name: "semibold",
        expansion: ".font_weight(600)",
        summary: "Semibold font weight (`600`).",
    },
    FlagSpec {
        name: "medium",
        expansion: ".font_weight(500)",
        summary: "Medium font weight (`500`).",
    },
    FlagSpec {
        name: "muted",
        expansion: ".bind_text_color(|| __theme.get().text_muted)",
        summary: "Reactive muted foreground text/icon color (`$text_muted`).",
    },
    FlagSpec {
        name: "selectable",
        expansion: ".selectable()",
        summary: "Enable pointer text selection and copy.",
    },
    FlagSpec {
        name: "non_selectable",
        expansion: ".non_selectable()",
        summary: "Disable pointer text selection.",
    },
    FlagSpec {
        name: "multiline",
        expansion: ".multiline(true)",
        summary: "Enable multi-line editing in `text_input`.",
    },
];

// =========================================================================
// Short `@events`
// =========================================================================

pub const SHORT_EVENTS: &[EventSpec] = &[
    EventSpec {
        name: "click",
        signature: "@click = <expr>",
        summary: "Pointer click / Enter / Space activation handler (untracked signal writes supported).",
        snippet: "@click = $0",
    },
    EventSpec {
        name: "double_click",
        signature: "@double_click = <expr>",
        summary: "Pointer double-click handler.",
        snippet: "@double_click = $0",
    },
    EventSpec {
        name: "click_async",
        signature: "@click_async = <async body>",
        summary: "Async click handler spawned on the runtime executor.",
        snippet: "@click_async = { $0 }",
    },
    EventSpec {
        name: "nav",
        signature: "@nav = \"/path\" | back | forward",
        summary: "Push route or navigate history via scoped `Router` context.",
        snippet: "@nav = \"${1:/}\"$0",
    },
    EventSpec {
        name: "replace",
        signature: "@replace = \"/path\"",
        summary: "Replace current route in scoped `Router` context.",
        snippet: "@replace = \"${1:/}\"$0",
    },
    EventSpec {
        name: "hover",
        signature: "@hover(hovered) = <expr>",
        summary: "Pointer hover state change callback (`bool`).",
        snippet: "@hover(${1:h}) = $0",
    },
    EventSpec {
        name: "focus",
        signature: "@focus(focused) = <expr>",
        summary: "Keyboard focus state change callback (`bool`).",
        snippet: "@focus(${1:focused}) = $0",
    },
    EventSpec {
        name: "change",
        signature: "@change(value) = <expr>",
        summary: "Text/value change callback (`&str`).",
        snippet: "@change(${1:val}) = $0",
    },
    EventSpec {
        name: "text_change",
        signature: "@text_change(value) = <expr>",
        summary: "Alias for `@change(value)` on text inputs.",
        snippet: "@text_change(${1:val}) = $0",
    },
    EventSpec {
        name: "submit",
        signature: "@submit(value) = <expr>",
        summary: "Enter submission callback on `text_input` (`&str`).",
        snippet: "@submit(${1:val}) = $0",
    },
    EventSpec {
        name: "submit_async",
        signature: "@submit_async(value) = <async body>",
        summary: "Async submission callback (`value: String`).",
        snippet: "@submit_async(${1:val}) = { $0 }",
    },
    EventSpec {
        name: "blur",
        signature: "@blur = <expr>",
        summary: "Focus-lost callback.",
        snippet: "@blur = $0",
    },
    EventSpec {
        name: "dismiss",
        signature: "@dismiss = <expr>",
        summary: "Light-dismiss / Esc callback on `modal` or `popover`.",
        snippet: "@dismiss = $0",
    },
    EventSpec {
        name: "key",
        signature: "@key(key, mods) = <bool>",
        summary: "Keyboard event handler; return `true` to mark handled.",
        snippet: "@key(${1:key}, ${2:mods}) = $0",
    },
    EventSpec {
        name: "key_event",
        signature: "@key_event(ev, ctx) = <bool>",
        summary: "Full `KeyEvent` + `KeyContext` handler.",
        snippet: "@key_event(${1:ev}, ${2:kctx}) = $0",
    },
    EventSpec {
        name: "shortcut",
        signature: "@shortcut(key, mods) = <bool>",
        summary: "Window-level keyboard shortcut handler.",
        snippet: "@shortcut(${1:key}, ${2:mods}) = $0",
    },
    EventSpec {
        name: "pointer_event",
        signature: "@pointer_event(ev) = <expr>",
        summary: "Low-level pointer press/move/release event handler.",
        snippet: "@pointer_event(${1:ev}) = $0",
    },
    EventSpec {
        name: "paste",
        signature: "@paste(text) = <bool>",
        summary: "Clipboard paste handler (`&str -> bool`).",
        snippet: "@paste(${1:txt}) = $0",
    },
    EventSpec {
        name: "ime",
        signature: "@ime(ev) = <expr>",
        summary: "IME preedit/commit event handler.",
        snippet: "@ime(${1:ev}) = $0",
    },
    EventSpec {
        name: "wheel",
        signature: "@wheel(ev) = <bool>",
        summary: "Mouse wheel / trackpad scroll event handler.",
        snippet: "@wheel(${1:ev}) = $0",
    },
    EventSpec {
        name: "wheel_event",
        signature: "@wheel_event(ev) = <bool>",
        summary: "Alias for `@wheel(ev)`.",
        snippet: "@wheel_event(${1:ev}) = $0",
    },
    EventSpec {
        name: "file_drop",
        signature: "@file_drop(paths, pt) = <expr>",
        summary: "OS drag-and-drop files callback.",
        snippet: "@file_drop(${1:paths}, ${2:pt}) = $0",
    },
    EventSpec {
        name: "layout_size",
        signature: "@layout_size(size) = <expr>",
        summary: "Layout size observer callback (`Size`).",
        snippet: "@layout_size(${1:sz}) = $0",
    },
];

pub const TAB_BAR_EVENTS: &[EventSpec] = &[
    EventSpec {
        name: "select",
        signature: "@select(id) = <expr>",
        summary: "Invoked when a tab is selected (`id: &str`).",
        snippet: "@select(${1:id}) = $0",
    },
    EventSpec {
        name: "close",
        signature: "@close(id) = <expr>",
        summary: "Invoked when a tab close button is clicked (`id: &str`).",
        snippet: "@close(${1:id}) = $0",
    },
    EventSpec {
        name: "detach",
        signature: "@detach(id) = <expr>",
        summary: "Invoked when a tab is detached to a new window (`id: &str`).",
        snippet: "@detach(${1:id}) = $0",
    },
    EventSpec {
        name: "context_menu",
        signature: "@context_menu(id, pos) = <expr>",
        summary: "Invoked on right-click over a tab (`id: &str, pos: Point`).",
        snippet: "@context_menu(${1:id}, ${2:pos}) = $0",
    },
];

pub const TREE_VIEW_EVENTS: &[EventSpec] = &[
    EventSpec {
        name: "activate",
        signature: "@activate(id) = <expr>",
        summary: "Invoked when a tree item is activated/opened (`id: &str`).",
        snippet: "@activate(${1:id}) = $0",
    },
    EventSpec {
        name: "context_menu",
        signature: "@context_menu(id, pos) = <expr>",
        summary: "Invoked on right-click over a tree row (`id: &str, pos: Point`).",
        snippet: "@context_menu(${1:id}, ${2:pos}) = $0",
    },
];

pub const CODE_EDITOR_EVENTS: &[EventSpec] = &[EventSpec {
    name: "context_menu",
    signature: "@context_menu(pos) = <expr>",
    summary: "Invoked on right-click inside the code editor (`pos: Point`).",
    snippet: "@context_menu(${1:pos}) = $0",
}];

pub const FILE_DIALOG_EVENTS: &[EventSpec] = &[EventSpec {
    name: "result",
    signature: "@result(res) = <expr>",
    summary: "Invoked when the file dialog finishes (`Option<PathBuf>`).",
    snippet: "@result(${1:res}) = $0",
}];

// =========================================================================
// Common View properties
// =========================================================================

pub const COMMON_PROPS: &[PropSpec] = &[
    // Dimensions
    PropSpec {
        name: "w",
        value_type: "px | % | full | @Length",
        supports_reactive: true,
        is_color: false,
        enum_values: &[("full", "Full width (`100%`).")],
        summary: "Element width (`43px`, `100%`, `full`, or `@expr`).",
        snippet: "w = ${1:100%}",
    },
    PropSpec {
        name: "width",
        value_type: "px | % | full | @Length",
        supports_reactive: true,
        is_color: false,
        enum_values: &[("full", "Full width (`100%`).")],
        summary: "Alias for `w`.",
        snippet: "width = ${1:100%}",
    },
    PropSpec {
        name: "h",
        value_type: "px | % | full | @Length",
        supports_reactive: true,
        is_color: false,
        enum_values: &[("full", "Full height (`100%`).")],
        summary: "Element height (`38px`, `100%`, `full`, or `@expr`).",
        snippet: "h = ${1:100%}",
    },
    PropSpec {
        name: "height",
        value_type: "px | % | full | @Length",
        supports_reactive: true,
        is_color: false,
        enum_values: &[("full", "Full height (`100%`).")],
        summary: "Alias for `h`.",
        snippet: "height = ${1:100%}",
    },
    PropSpec {
        name: "size",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Equal width and height (`w(px).h(px)`), or font/icon size on `text`/`icon`.",
        snippet: "size = ${1:16px}",
    },
    PropSpec {
        name: "min_w",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Minimum width in logical pixels (use `0px` to allow flex shrinking).",
        snippet: "min_w = ${1:0px}",
    },
    PropSpec {
        name: "max_w",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Maximum width in logical pixels.",
        snippet: "max_w = ${1:480px}",
    },
    PropSpec {
        name: "min_h",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Minimum height in logical pixels (use `0px` for scrollable flex children).",
        snippet: "min_h = ${1:0px}",
    },
    PropSpec {
        name: "max_h",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Maximum height in logical pixels.",
        snippet: "max_h = ${1:320px}",
    },
    PropSpec {
        name: "full",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Sets `w_full().h_full()` (also usable as bare flag `full`).",
        snippet: "full",
    },
    PropSpec {
        name: "center",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Centers children along both axes (also usable as bare flag `center`).",
        snippet: "center",
    },
    // Spacing
    PropSpec {
        name: "p",
        value_type: "px | (v, h) | (t, r, b, l)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Padding (`12px`, `(6px, 12px)`, or `(t, r, b, l)`).",
        snippet: "p = ${1:8px}",
    },
    PropSpec {
        name: "padding",
        value_type: "px | (v, h) | (t, r, b, l)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `p`.",
        snippet: "padding = ${1:8px}",
    },
    PropSpec {
        name: "px",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Horizontal (left & right) padding.",
        snippet: "px = ${1:12px}",
    },
    PropSpec {
        name: "py",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Vertical (top & bottom) padding.",
        snippet: "py = ${1:6px}",
    },
    PropSpec {
        name: "m",
        value_type: "px | (v, h) | (t, r, b, l)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Outer margin around the element.",
        snippet: "m = ${1:4px}",
    },
    PropSpec {
        name: "margin",
        value_type: "px | (v, h) | (t, r, b, l)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `m`.",
        snippet: "margin = ${1:4px}",
    },
    PropSpec {
        name: "hit_slop",
        value_type: "px | (v, h) | (t, r, b, l)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Expands invisible pointer hit-testing bounds without changing layout.",
        snippet: "hit_slop = ${1:4px}",
    },
    PropSpec {
        name: "gap",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Spacing between flex/grid children.",
        snippet: "gap = ${1:8px}",
    },
    // Flex & Grid
    PropSpec {
        name: "grow",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Flex grow factor (or bare flag `grow` for `1.0`).",
        snippet: "grow = ${1:1.0}",
    },
    PropSpec {
        name: "flex_grow",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `grow`.",
        snippet: "flex_grow = ${1:1.0}",
    },
    PropSpec {
        name: "wrap",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Wrap flex items onto multiple lines (or bare flag `wrap`).",
        snippet: "wrap",
    },
    PropSpec {
        name: "flex_wrap",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Alias for `wrap`.",
        snippet: "flex_wrap = true",
    },
    PropSpec {
        name: "align",
        value_type: "start | center | end | stretch",
        supports_reactive: false,
        is_color: false,
        enum_values: ALIGN_VALUES,
        summary: "Cross-axis child alignment.",
        snippet: "align = ${1|start,center,end,stretch|}",
    },
    PropSpec {
        name: "justify",
        value_type: "start | center | end | between | around | evenly",
        supports_reactive: false,
        is_color: false,
        enum_values: JUSTIFY_VALUES,
        summary: "Main-axis child justification.",
        snippet: "justify = ${1|start,center,end,between,around,evenly|}",
    },
    PropSpec {
        name: "auto_fit",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Responsive grid `auto-fit` minimum track width.",
        snippet: "auto_fit = ${1:220px}",
    },
    PropSpec {
        name: "clip",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Clip overflowing child visuals (or bare flag `clip`).",
        snippet: "clip",
    },
    PropSpec {
        name: "overflow",
        value_type: "visible | clip | hidden | scroll_y | scroll_x | scroll",
        supports_reactive: false,
        is_color: false,
        enum_values: OVERFLOW_VALUES,
        summary: "Overflow clipping and scrolling behavior.",
        snippet: "overflow = ${1|visible,clip,scroll_y,scroll_x,scroll|}",
    },
    // Colors & Decoration
    PropSpec {
        name: "bg",
        value_type: "$token | #hex | transparent | @Color",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Background fill color. `$theme` tokens auto-promote to zero-cost reactive bindings.",
        snippet: "bg = ${1:\\$surface}",
    },
    PropSpec {
        name: "hover_bg",
        value_type: "$token | #hex | @Color",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Background fill while hovered.",
        snippet: "hover_bg = ${1:\\$surface_hover}",
    },
    PropSpec {
        name: "active_bg",
        value_type: "$token | #hex | @Color",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Background fill while pressed.",
        snippet: "active_bg = ${1:\\$surface_active}",
    },
    PropSpec {
        name: "color",
        value_type: "$token | #hex | transparent | @Color",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Foreground text or icon ink color.",
        snippet: "color = ${1:\\$text}",
    },
    PropSpec {
        name: "muted",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Reactive `$text_muted` foreground color (also usable as bare flag `muted`).",
        snippet: "muted",
    },
    PropSpec {
        name: "focus_ring",
        value_type: "$token | #hex | @Color",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Keyboard focus outline color.",
        snippet: "focus_ring = ${1:\\$focus_ring}",
    },
    PropSpec {
        name: "border",
        value_type: "(px, color) | color | @(px, expr)",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Border width & color, e.g. `(1px, $border)` or `@(1px, if active { $accent } else { $border })`.",
        snippet: "border = (1px, ${1:\\$border})",
    },
    PropSpec {
        name: "rounded",
        value_type: "px | $radius_*",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Corner radius in pixels or `$radius_sm`/`$radius_md`/`$radius_lg`.",
        snippet: "rounded = ${1:6px}",
    },
    PropSpec {
        name: "radius",
        value_type: "px | $radius_*",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `rounded`.",
        snippet: "radius = ${1:6px}",
    },
    PropSpec {
        name: "shadow",
        value_type: "(blur_px, offset_y_px, color)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Drop shadow `(blur, offset_y, color)`.",
        snippet: "shadow = (${1:16px}, ${2:6px}, ${3:#00000044})",
    },
    PropSpec {
        name: "opacity",
        value_type: "f32 | @f32",
        supports_reactive: true,
        is_color: false,
        enum_values: &[],
        summary: "Opacity (`0.0..=1.0`), static or reactive `@expr`.",
        snippet: "opacity = ${1:0.8}",
    },
    PropSpec {
        name: "transform",
        value_type: "@Transform2D",
        supports_reactive: true,
        is_color: false,
        enum_values: &[],
        summary: "Reactive 2D affine transform binding.",
        snippet: "transform = @$0",
    },
    PropSpec {
        name: "visible",
        value_type: "bool | @bool",
        supports_reactive: true,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Static or reactive visibility (`visible = @is_open`).",
        snippet: "visible = @$0",
    },
    PropSpec {
        name: "inert",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Make subtree non-interactive.",
        snippet: "inert = true",
    },
    PropSpec {
        name: "cursor",
        value_type: "CursorShape | @CursorShape",
        supports_reactive: true,
        is_color: false,
        enum_values: CURSOR_VALUES,
        summary: "Hover mouse cursor shape.",
        snippet: "cursor = ${1|pointer,default,text,grab,ew_resize,ns_resize|}",
    },
    // Typography
    PropSpec {
        name: "font_size",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Font size in logical pixels.",
        snippet: "font_size = ${1:13px}",
    },
    PropSpec {
        name: "font_weight",
        value_type: "normal | medium | semibold | bold | 100..900",
        supports_reactive: false,
        is_color: false,
        enum_values: WEIGHT_VALUES,
        summary: "Font weight.",
        snippet: "font_weight = ${1|600,500,700,400|}",
    },
    PropSpec {
        name: "weight",
        value_type: "normal | medium | semibold | bold | 100..900",
        supports_reactive: false,
        is_color: false,
        enum_values: WEIGHT_VALUES,
        summary: "Shorthand for `font_weight`.",
        snippet: "weight = ${1|600,500,700,400|}",
    },
    PropSpec {
        name: "font_family",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Font family name (e.g. `\"monospace\"`).",
        snippet: "font_family = \"${1:monospace}\"",
    },
    PropSpec {
        name: "family",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Shorthand for `font_family`.",
        snippet: "family = \"${1:monospace}\"",
    },
    PropSpec {
        name: "line_height",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Line height multiplier.",
        snippet: "line_height = ${1:1.4}",
    },
    PropSpec {
        name: "text_wrap",
        value_type: "wrap | nowrap | balance | pretty | ellipsis",
        supports_reactive: false,
        is_color: false,
        enum_values: TEXT_WRAP_VALUES,
        summary: "Text wrapping mode.",
        snippet: "text_wrap = ${1|wrap,nowrap,ellipsis,balance,pretty|}",
    },
    PropSpec {
        name: "text_align",
        value_type: "start | center | end",
        supports_reactive: false,
        is_color: false,
        enum_values: TEXT_ALIGN_VALUES,
        summary: "Horizontal text alignment.",
        snippet: "text_align = ${1|start,center,end|}",
    },
    PropSpec {
        name: "trim_text_box",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Optical text-box vertical trim (or bare flag `trim`).",
        snippet: "trim",
    },
    PropSpec {
        name: "trim",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Shorthand for `trim_text_box`.",
        snippet: "trim",
    },
    PropSpec {
        name: "selectable",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Allow or disallow user text selection.",
        snippet: "selectable = ${1|true,false|}",
    },
    PropSpec {
        name: "multiline",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Enable multi-line input mode.",
        snippet: "multiline = true",
    },
    PropSpec {
        name: "text",
        value_type: "@String",
        supports_reactive: true,
        is_color: false,
        enum_values: &[],
        summary: "Reactive text binding (`.bind_text(...)`).",
        snippet: "text = @$0",
    },
    // Accessibility, Tooltips & Theme
    PropSpec {
        name: "role",
        value_type: "Role",
        supports_reactive: false,
        is_color: false,
        enum_values: ROLE_VALUES,
        summary: "Accessibility semantic role (AT-SPI / UIA / NSAccessibility).",
        snippet: "role = ${1|button,tab,checkbox,dialog,list,tree|}",
    },
    PropSpec {
        name: "aria_label",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Accessible screen-reader label.",
        snippet: "aria_label = \"${1:Label}\"",
    },
    PropSpec {
        name: "focusable",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Allow keyboard tab-focus on this element.",
        snippet: "focusable = true",
    },
    PropSpec {
        name: "focus_handle",
        value_type: "FocusHandle",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Attach programmatic `FocusHandle` for `.focus()` / `.blur()`.",
        snippet: "focus_handle = $0",
    },
    PropSpec {
        name: "disabled",
        value_type: "bool | @bool",
        supports_reactive: true,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Disable interaction (static or reactive `@expr`).",
        snippet: "disabled = $0",
    },
    PropSpec {
        name: "tooltip",
        value_type: "&str | @String",
        supports_reactive: true,
        is_color: false,
        enum_values: &[],
        summary: "Wrap element in a themed hover/focus tooltip (supports `@t(\"key\")`).",
        snippet: "tooltip = @t(\"${1:key}\")",
    },
    PropSpec {
        name: "tooltip_shortcut",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Keyboard shortcut badge shown inside the tooltip (requires `tooltip`).",
        snippet: "tooltip_shortcut = \"${1:Ctrl+P}\"",
    },
    PropSpec {
        name: "tooltip_placement",
        value_type: "AnchorPlacement",
        supports_reactive: false,
        is_color: false,
        enum_values: PLACEMENT_VALUES,
        summary: "Tooltip anchor placement (requires `tooltip`).",
        snippet: "tooltip_placement = ${1|bottom,right,top,left|}",
    },
    PropSpec {
        name: "theme",
        value_type: "Theme",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Explicit `Theme` handle override (defaults to scoped `use_context::<Theme>()`).",
        snippet: "theme = $0",
    },
    // Direct event callbacks
    PropSpec {
        name: "on_click",
        value_type: "Fn()",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust click callback closure (prefer `@click = ...`).",
        snippet: "on_click = move || { $0 }",
    },
    PropSpec {
        name: "on_double_click",
        value_type: "Fn()",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust double-click callback closure.",
        snippet: "on_double_click = move || { $0 }",
    },
    PropSpec {
        name: "on_click_async",
        value_type: "Fn() -> Future",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust async click callback.",
        snippet: "on_click_async = move || async move { $0 }",
    },
    PropSpec {
        name: "on_hover",
        value_type: "Fn(bool)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust hover callback (prefer `@hover(h) = ...`).",
        snippet: "on_hover = move |h| { $0 }",
    },
    PropSpec {
        name: "on_focus",
        value_type: "Fn(bool)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust focus callback.",
        snippet: "on_focus = move |f| { $0 }",
    },
    PropSpec {
        name: "on_text_change",
        value_type: "Fn(&str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust text-change callback.",
        snippet: "on_text_change = move |s| { $0 }",
    },
    PropSpec {
        name: "on_submit",
        value_type: "Fn(&str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust submit callback.",
        snippet: "on_submit = move |s| { $0 }",
    },
    PropSpec {
        name: "on_submit_async",
        value_type: "Fn(String) -> Future",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust async submit callback.",
        snippet: "on_submit_async = move |s| async move { $0 }",
    },
    PropSpec {
        name: "on_blur",
        value_type: "Fn()",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust blur callback.",
        snippet: "on_blur = move || { $0 }",
    },
    PropSpec {
        name: "on_dismiss",
        value_type: "Fn()",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust dismiss callback.",
        snippet: "on_dismiss = move || { $0 }",
    },
    PropSpec {
        name: "on_key",
        value_type: "Fn(Key, Modifiers) -> bool",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust key callback.",
        snippet: "on_key = move |k, m| { $0 }",
    },
    PropSpec {
        name: "on_key_event",
        value_type: "Fn(&KeyEvent, &KeyContext) -> bool",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust full key event callback.",
        snippet: "on_key_event = move |ev, ctx| { $0 }",
    },
    PropSpec {
        name: "on_shortcut",
        value_type: "Fn(Key, Modifiers) -> bool",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust shortcut callback.",
        snippet: "on_shortcut = move |k, m| { $0 }",
    },
    PropSpec {
        name: "on_pointer_event",
        value_type: "Fn(&PointerEvent)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust pointer event callback.",
        snippet: "on_pointer_event = move |ev| { $0 }",
    },
    PropSpec {
        name: "on_paste",
        value_type: "Fn(&str) -> bool",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust clipboard paste callback.",
        snippet: "on_paste = move |s| { $0 }",
    },
    PropSpec {
        name: "on_ime",
        value_type: "Fn(&ImeEvent)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust IME event callback.",
        snippet: "on_ime = move |ev| { $0 }",
    },
    PropSpec {
        name: "on_wheel",
        value_type: "Fn(f32, f32)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust wheel callback.",
        snippet: "on_wheel = move |dx, dy| { $0 }",
    },
    PropSpec {
        name: "on_wheel_event",
        value_type: "Fn(&WheelEvent) -> bool",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust full wheel event callback.",
        snippet: "on_wheel_event = move |ev| { $0 }",
    },
    PropSpec {
        name: "on_file_drop",
        value_type: "Fn(&[PathBuf], Point)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust file-drop callback.",
        snippet: "on_file_drop = move |paths, pt| { $0 }",
    },
    PropSpec {
        name: "on_layout_size",
        value_type: "Fn(Size)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust layout-size callback.",
        snippet: "on_layout_size = move |sz| { $0 }",
    },
];

// =========================================================================
// Widget-specific properties
// =========================================================================

const TEXT_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "value",
        value_type: "&str | @String",
        supports_reactive: true,
        is_color: false,
        enum_values: &[],
        summary: "Static or reactive text content.",
        snippet: "value = $0",
    },
    PropSpec {
        name: "size",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Font size alias on `text(...)`.",
        snippet: "size = ${1:13px}",
    },
];

const RICH_TEXT_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "value",
        value_type: "RichText",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "`RichText` content.",
        snippet: "value = $0",
    },
    PropSpec {
        name: "palette",
        value_type: "RichTextPalette",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Color palette for links, code spans, and spoilers.",
        snippet: "palette = $0",
    },
    PropSpec {
        name: "size",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Base font size.",
        snippet: "size = ${1:13px}",
    },
];

const TEXT_INPUT_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "placeholder",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Placeholder text shown when input is empty.",
        snippet: "placeholder = \"${1:Type here...}\"",
    },
    PropSpec {
        name: "bind",
        value_type: "Signal<String>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bind to a `Signal<String>` (auto `.bind_text` + `.on_text_change`).",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "value",
        value_type: "&str | @String",
        supports_reactive: true,
        is_color: false,
        enum_values: &[],
        summary: "One-way text binding.",
        snippet: "value = @$0",
    },
];

const IMAGE_PROPS: &[PropSpec] = &[PropSpec {
    name: "src",
    value_type: "ImageFrame | @Signal<ImageFrame>",
    supports_reactive: true,
    is_color: false,
    enum_values: &[],
    summary: "Static or reactive `ImageFrame` source.",
    snippet: "src = $0",
}];

const VIRTUAL_LIST_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "count",
        value_type: "usize",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Total item count.",
        snippet: "count = $0",
    },
    PropSpec {
        name: "item_height",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Fixed logical height per row.",
        snippet: "item_height = ${1:36px}",
    },
    PropSpec {
        name: "reverse",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Anchor scroll at bottom (chat-style reverse list).",
        snippet: "reverse = true",
    },
    PropSpec {
        name: "builder",
        value_type: "Fn(usize) -> View",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Item builder closure `|idx| -> View`.",
        snippet: "builder = |${1:idx}| $0",
    },
    PropSpec {
        name: "item",
        value_type: "Fn(usize) -> View",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `builder`.",
        snippet: "item = |${1:idx}| $0",
    },
];

const MODAL_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "light_dismiss",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Dismiss modal on backdrop click or `Esc` (default `true`).",
        snippet: "light_dismiss = ${1|true,false|}",
    },
    PropSpec {
        name: "scrim",
        value_type: "Color",
        supports_reactive: false,
        is_color: true,
        enum_values: &[],
        summary: "Backdrop scrim color.",
        snippet: "scrim = ${1:#00000088}",
    },
];

const POPOVER_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "anchor",
        value_type: "Option<Rect>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Optional anchor rectangle.",
        snippet: "anchor = $0",
    },
    PropSpec {
        name: "placement",
        value_type: "AnchorPlacement",
        supports_reactive: false,
        is_color: false,
        enum_values: PLACEMENT_VALUES,
        summary: "Popover placement relative to anchor.",
        snippet: "placement = ${1|bottom_start,bottom,top,right,left|}",
    },
    PropSpec {
        name: "offset",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Gap between anchor and popover (default `6px`).",
        snippet: "offset = ${1:6px}",
    },
    PropSpec {
        name: "light_dismiss",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Dismiss on outside click or `Esc`.",
        snippet: "light_dismiss = ${1|true,false|}",
    },
];

const CARD_PROPS: &[PropSpec] = &[PropSpec {
    name: "title",
    value_type: "&str | @String",
    supports_reactive: true,
    is_color: false,
    enum_values: &[],
    summary: "Optional static or reactive card header title.",
    snippet: "title = \"${1:Title}\"",
}];

const BUTTON_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "variant",
        value_type: "primary | secondary | ghost | danger",
        supports_reactive: false,
        is_color: false,
        enum_values: BUTTON_VARIANT_VALUES,
        summary: "Visual button style variant.",
        snippet: "variant = ${1|primary,secondary,ghost,danger|}",
    },
    PropSpec {
        name: "size",
        value_type: "sm | md | lg",
        supports_reactive: false,
        is_color: false,
        enum_values: BUTTON_SIZE_VALUES,
        summary: "Button size metrics (`sm`, `md`, `lg`).",
        snippet: "size = ${1|md,sm,lg|}",
    },
    PropSpec {
        name: "loading_label",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Label displayed while `@click_async` is in flight.",
        snippet: "loading_label = \"${1:Loading...}\"",
    },
];

const ACTION_BUTTON_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "variant",
        value_type: "primary | secondary | ghost | danger",
        supports_reactive: false,
        is_color: false,
        enum_values: BUTTON_VARIANT_VALUES,
        summary: "Visual button style variant.",
        snippet: "variant = ${1|primary,secondary,ghost,danger|}",
    },
    PropSpec {
        name: "size",
        value_type: "sm | md | lg",
        supports_reactive: false,
        is_color: false,
        enum_values: BUTTON_SIZE_VALUES,
        summary: "Button size metrics.",
        snippet: "size = ${1|md,sm,lg|}",
    },
    PropSpec {
        name: "loading_label",
        value_type: "&str",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Loading label while action runs.",
        snippet: "loading_label = \"${1:Working...}\"",
    },
    PropSpec {
        name: "action",
        value_type: "AsyncAction",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "`AsyncAction` handle bound to this button.",
        snippet: "action = $0",
    },
];

const ICON_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "size",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Square vector icon size in logical pixels (default `16px`).",
        snippet: "size = ${1:16px}",
    },
    PropSpec {
        name: "color",
        value_type: "$token | #hex | @Color",
        supports_reactive: true,
        is_color: true,
        enum_values: &[],
        summary: "Static or reactive icon tint color.",
        snippet: "color = ${1:\\$text}",
    },
    PropSpec {
        name: "muted",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Tint icon with `$text_muted` (also usable as bare flag `muted`).",
        snippet: "muted",
    },
];

const TOOL_BUTTON_TOGGLE_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "bind",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bind active state and click toggle to a `Signal<bool>`.",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "active",
        value_type: "bool | @bool",
        supports_reactive: true,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Reactive active/pressed highlight predicate.",
        snippet: "active = @$0",
    },
];

const HAIRLINE_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "vertical",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Render a 1px vertical separator instead of horizontal (or bare flag `vertical`).",
        snippet: "vertical",
    },
    PropSpec {
        name: "alpha",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Override alpha on `$border_subtle` (e.g. `0.65`).",
        snippet: "alpha = ${1:0.65}",
    },
];

const BADGE_PROPS: &[PropSpec] = &[PropSpec {
    name: "accent",
    value_type: "bool",
    supports_reactive: false,
    is_color: false,
    enum_values: BOOL_VALUES,
    summary: "Use accent tint styling (also usable as bare flag `accent`).",
    snippet: "accent",
}];

const CHECKBOX_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "bind",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bound `Signal<bool>`.",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "checked",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "checked = $0",
    },
    PropSpec {
        name: "value",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "value = $0",
    },
];

const SWITCH_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "bind",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bound `Signal<bool>`.",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "on",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "on = $0",
    },
    PropSpec {
        name: "value",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "value = $0",
    },
];

const SLIDER_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "min",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Minimum value (default `0.0`).",
        snippet: "min = ${1:0.0}",
    },
    PropSpec {
        name: "max",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Maximum value (default `100.0`).",
        snippet: "max = ${1:100.0}",
    },
    PropSpec {
        name: "step",
        value_type: "f32",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Step increment (default `1.0`).",
        snippet: "step = ${1:1.0}",
    },
    PropSpec {
        name: "bind",
        value_type: "Signal<f32>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bound `Signal<f32>`.",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "value",
        value_type: "Signal<f32>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "value = $0",
    },
];

const PROGRESS_PROPS: &[PropSpec] = &[PropSpec {
    name: "value",
    value_type: "Signal<f32>",
    supports_reactive: false,
    is_color: false,
    enum_values: &[],
    summary: "Progress `Signal<f32>` in `0.0..=1.0`.",
    snippet: "value = $0",
}];

const DIVIDER_PROPS: &[PropSpec] = &[PropSpec {
    name: "label",
    value_type: "&str",
    supports_reactive: false,
    is_color: false,
    enum_values: &[],
    summary: "Optional centered divider label.",
    snippet: "label = \"${1:Section}\"",
}];

const SEARCH_INPUT_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "bind",
        value_type: "Signal<String>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bound query `Signal<String>`.",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "query",
        value_type: "Signal<String>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "query = $0",
    },
    PropSpec {
        name: "value",
        value_type: "Signal<String>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "value = $0",
    },
];

const CHIP_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "bind",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Two-way bound selection `Signal<bool>`.",
        snippet: "bind = $0",
    },
    PropSpec {
        name: "selected",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Alias for `bind`.",
        snippet: "selected = $0",
    },
];

const TAB_BAR_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "tabs",
        value_type: "Signal<Vec<TabItem>>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive list of tabs.",
        snippet: "tabs = $0",
    },
    PropSpec {
        name: "active",
        value_type: "Signal<Option<String>>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Active tab ID signal.",
        snippet: "active = $0",
    },
    PropSpec {
        name: "on_select",
        value_type: "Fn(&str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust tab selection callback (or `@select(id) = ...`).",
        snippet: "on_select = move |id| { $0 }",
    },
    PropSpec {
        name: "on_close",
        value_type: "Fn(&str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust tab close callback (or `@close(id) = ...`).",
        snippet: "on_close = move |id| { $0 }",
    },
    PropSpec {
        name: "on_detach",
        value_type: "Fn(&str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct Rust tab detach callback (or `@detach(id) = ...`).",
        snippet: "on_detach = move |id| { $0 }",
    },
];

const TREE_VIEW_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "roots",
        value_type: "Signal<Vec<TreeNode>>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive tree root nodes signal.",
        snippet: "roots = $0",
    },
    PropSpec {
        name: "state",
        value_type: "TreeViewState",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Expansion & selection `TreeViewState`.",
        snippet: "state = $0",
    },
    PropSpec {
        name: "on_activate",
        value_type: "Fn(&str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct activation callback (or `@activate(id) = ...`).",
        snippet: "on_activate = move |id| { $0 }",
    },
    PropSpec {
        name: "on_drop",
        value_type: "Fn(&str, &str)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Optional drag-and-drop reorder callback.",
        snippet: "on_drop = $0",
    },
];

const CODE_EDITOR_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "state",
        value_type: "&CodeEditorState",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Editor buffer & cursor state.",
        snippet: "state = $0",
    },
    PropSpec {
        name: "config",
        value_type: "CodeEditorConfig",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Full `CodeEditorConfig` override.",
        snippet: "config = $0",
    },
    PropSpec {
        name: "minimap",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive minimap visibility signal.",
        snippet: "minimap = $0",
    },
    PropSpec {
        name: "font_size",
        value_type: "Signal<f32>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive editor font-size signal.",
        snippet: "font_size = $0",
    },
    PropSpec {
        name: "auto_close",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive auto-closing brackets/quotes signal.",
        snippet: "auto_close = $0",
    },
    PropSpec {
        name: "tab_spaces",
        value_type: "Signal<usize>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive Tab indentation width signal (spaces).",
        snippet: "tab_spaces = $0",
    },
];

const CONTEXT_MENU_PROPS: &[PropSpec] = &[PropSpec {
    name: "state",
    value_type: "ContextMenuState",
    supports_reactive: false,
    is_color: false,
    enum_values: &[],
    summary: "Shared reactive `ContextMenuState` controlling open anchor & items.",
    snippet: "state = $0",
}];

const SPLIT_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "orientation",
        value_type: "horizontal | vertical",
        supports_reactive: false,
        is_color: false,
        enum_values: ORIENTATION_VALUES,
        summary: "Split axis (`horizontal` or `vertical`).",
        snippet: "orientation = ${1|horizontal,vertical|}",
    },
    PropSpec {
        name: "size",
        value_type: "Signal<f32>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Reactive split pane size in logical pixels.",
        snippet: "size = $0",
    },
    PropSpec {
        name: "first_open",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Optional collapsible signal for the 1st pane.",
        snippet: "first_open = $0",
    },
    PropSpec {
        name: "second_open",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Optional collapsible signal for the 2nd pane.",
        snippet: "second_open = $0",
    },
    PropSpec {
        name: "min_first",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Minimum size of 1st pane.",
        snippet: "min_first = ${1:160px}",
    },
    PropSpec {
        name: "max_first",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Maximum size of 1st pane.",
        snippet: "max_first = ${1:520px}",
    },
    PropSpec {
        name: "min_second",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Minimum size of 2nd pane.",
        snippet: "min_second = ${1:200px}",
    },
    PropSpec {
        name: "default_first",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Double-click reset size for the split handle.",
        snippet: "default_first = ${1:240px}",
    },
    PropSpec {
        name: "handle_size",
        value_type: "px",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Visual thickness of the splitter bar.",
        snippet: "handle_size = ${1:1px}",
    },
    PropSpec {
        name: "size_second",
        value_type: "bool",
        supports_reactive: false,
        is_color: false,
        enum_values: BOOL_VALUES,
        summary: "Measure `size` from the 2nd pane instead of the 1st.",
        snippet: "size_second = true",
    },
];

const BREADCRUMB_PROPS: &[PropSpec] = &[PropSpec {
    name: "items",
    value_type: "Vec<BreadcrumbItem>",
    supports_reactive: false,
    is_color: false,
    enum_values: &[],
    summary: "Breadcrumb segments.",
    snippet: "items = $0",
}];

const COMMAND_PALETTE_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "open",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Open/closed state signal.",
        snippet: "open = $0",
    },
    PropSpec {
        name: "items",
        value_type: "Signal<Vec<CommandItem>>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Dynamic command items signal.",
        snippet: "items = $0",
    },
    PropSpec {
        name: "labels",
        value_type: "CommandPaletteLabels",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Optional localized UI strings.",
        snippet: "labels = $0",
    },
];

const FILE_DIALOG_PROPS: &[PropSpec] = &[
    PropSpec {
        name: "config",
        value_type: "Signal<FileDialogConfig>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "File dialog mode & filters signal.",
        snippet: "config = $0",
    },
    PropSpec {
        name: "open",
        value_type: "Signal<bool>",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Open/closed state signal.",
        snippet: "open = $0",
    },
    PropSpec {
        name: "on_result",
        value_type: "Fn(Option<PathBuf>)",
        supports_reactive: false,
        is_color: false,
        enum_values: &[],
        summary: "Direct result callback (or `@result(r) = ...`).",
        snippet: "on_result = move |r| { $0 }",
    },
];

// =========================================================================
// Built-in tags (Core + UI)
// =========================================================================

pub const TAGS: &[TagSpec] = &[
    // Core layout & primitives
    TagSpec {
        name: "col",
        category: TagCategory::Core,
        signature: "col(w?, h?, p?, gap?, align?, justify?, bg?, ...flags)",
        summary: "Vertical flex column container (`iney_core::col`).",
        example: "col(full, p = 12px, gap = 8px, bg = $surface)\n    text(\"Hello\")",
        snippet: "col($1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "row",
        category: TagCategory::Core,
        signature: "row(w?, h?, p?, gap?, align?, justify?, bg?, ...flags)",
        summary: "Horizontal flex row container (`iney_core::row`).",
        example: "row(w = 100%, gap = 8px, align = center, justify = between)",
        snippet: "row($1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "stack",
        category: TagCategory::Core,
        signature: "stack(w?, h?, align?, justify?, ...flags)",
        summary: "Layered Z-stack overlay container (`iney_core::stack`).",
        example: "stack(full)\n    @view content\n    @view overlay",
        snippet: "stack($1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "grid",
        category: TagCategory::Core,
        signature: "grid(auto_fit = 220px, gap = 12px, ...)",
        summary: "Responsive 2D grid container (`iney_core::grid`).",
        example: "grid(w = 100%, auto_fit = 240px, gap = 12px)",
        snippet: "grid(auto_fit = ${1:220px}, gap = ${2:12px})$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "scroll",
        category: TagCategory::Core,
        signature: "scroll(w?, h?, grow?, p?, gap?, ...flags)",
        summary: "Vertically scrollable container (`iney_core::scroll_y`).",
        example: "scroll(w = 100%, grow, min_h = 0px, gap = 4px)",
        snippet: "scroll(w = 100%, grow, min_h = 0px$1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "scroll_y",
        category: TagCategory::Core,
        signature: "scroll_y(w?, h?, grow?, p?, gap?, ...flags)",
        summary: "Vertically scrollable container (`iney_core::scroll_y`).",
        example: "scroll_y(w = 100%, grow, min_h = 0px, gap = 4px)",
        snippet: "scroll_y(w = 100%, grow, min_h = 0px$1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "scroll_x",
        category: TagCategory::Core,
        signature: "scroll_x(w?, h?, gap?, ...flags)",
        summary: "Horizontally scrollable container (`iney_core::scroll_x`).",
        example: "scroll_x(w = 100%, gap = 8px)",
        snippet: "scroll_x(w = 100%$1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "spacer",
        category: TagCategory::Core,
        signature: "spacer()",
        summary: "Flexible spacer that absorbs remaining space (`flex_grow(1.0)`).",
        example: "row(w = 100%)\n    text(\"Left\")\n    spacer()\n    text(\"Right\")",
        snippet: "spacer()",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "text",
        category: TagCategory::Core,
        signature: "text(content | @reactive, size = 13px, color = $text, ...flags)",
        summary: "Static or reactive text node (`iney_core::text` / `text_reactive`). Supports `size`, `weight`, `mono`, `muted`, `trim`, `nowrap`, `ellipsis`, `semibold`, `bold`.",
        example: "text(@t(\"sidebar.explorer\"), size = 12px, semibold, trim, muted)",
        snippet: "text(${1:\"\"}$2)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "content: &str | @String",
            doc: "Static string, Rust expression, or `@reactive` / `@t(\"key\")`.",
        }],
        specific_props: TEXT_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "rich_text",
        category: TagCategory::Core,
        signature: "rich_text(value: RichText, palette?, size?)",
        summary: "Inline formatted rich text with links, code spans, and spoilers (`iney_core::rich_text`).",
        example: "rich_text(doc, size = 13px, palette = pal)",
        snippet: "rich_text(${1:value})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "value: RichText",
            doc: "`RichText` document expression.",
        }],
        specific_props: RICH_TEXT_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "text_input",
        category: TagCategory::Core,
        signature: "text_input(placeholder, bind = sig | value = @expr, @submit(v) = ...)",
        summary: "Interactive text input with IME, clipboard, selection, and undo/redo (`iney_core::text_input`).",
        example: "text_input(\"Find...\", bind = query, w = 100%, @submit(_) = find_next())",
        snippet: "text_input(\"${1:Placeholder}\", bind = ${2:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "placeholder: &str",
            doc: "Placeholder text shown when empty.",
        }],
        specific_props: TEXT_INPUT_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "image",
        category: TagCategory::Core,
        signature: "image(frame | @sig, w?, h?, rounded?)",
        summary: "GPU RGBA8 image / live texture surface (`iney_core::image_canvas`).",
        example: "image(@frame_sig, w = 320px, h = 180px, rounded = 8px)",
        snippet: "image(${1:frame})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "src: ImageFrame | @Signal<ImageFrame>",
            doc: "Static or reactive image frame.",
        }],
        specific_props: IMAGE_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "virtual_list",
        category: TagCategory::Core,
        signature: "virtual_list(count = n, item_height = 40px, builder = |idx| ...)",
        summary: "O(visible) virtualized list supporting 100k+ items (`iney_core::virtual_list`).",
        example: "virtual_list(count = items.len(), item_height = 32px, builder = |i| render_row(i))",
        snippet: "virtual_list(count = ${1:count}, item_height = ${2:36px}, builder = |${3:i}| $0)",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "count: usize",
                doc: "Total number of items.",
            },
            ParamDoc {
                label: "item_height: px",
                doc: "Logical height per row.",
            },
            ParamDoc {
                label: "builder: Fn(usize) -> View",
                doc: "Row builder closure.",
            },
        ],
        specific_props: VIRTUAL_LIST_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "modal",
        category: TagCategory::Core,
        signature: "modal(light_dismiss = true, scrim?, @dismiss = ...)",
        summary: "Top-layer focus-trapped modal dialog (`iney_core::modal_dialog`).",
        example: "modal(light_dismiss = true, @dismiss = open = false)\n    card(title = \"Confirm\")",
        snippet: "modal(light_dismiss = true, @dismiss = $1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: MODAL_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "popover",
        category: TagCategory::Core,
        signature: "popover(anchor?, placement = bottom_start, offset = 6px, @dismiss = ...)",
        summary: "Anchor-positioned top-layer popover (`iney_core::popover`).",
        example: "popover(placement = bottom_start, @dismiss = open = false)",
        snippet: "popover(placement = ${1|bottom_start,bottom,top,right,left|}, @dismiss = $2)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: POPOVER_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    // Themed `iney-ui` components
    TagSpec {
        name: "pressable",
        category: TagCategory::Ui,
        signature: "pressable(w?, h?, p?, gap?, hover_bg?, @click = ..., ...flags)",
        summary: "Accessible interactive row (`align_center`, `Pointer` cursor, `Role::Button`, `focusable`, themed `focus_ring`).",
        example: "pressable(px = 8px, py = 6px, rounded = 6px, hover_bg = $surface_hover, @click = on_press())",
        snippet: "pressable($1, @click = $2)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "card",
        category: TagCategory::Ui,
        signature: "card(title?, gap = 10px, ...)",
        summary: "Elevated themed surface card container (`iney_ui::card`).",
        example: "card(\"Settings\", gap = 12px)\n    switch(\"Dark mode\", bind = dark)",
        snippet: "card(\"${1:Title}\")$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "title?: &str | @String",
            doc: "Optional card heading (static or `@reactive`).",
        }],
        specific_props: CARD_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "button",
        category: TagCategory::Ui,
        signature: "button(label | @reactive, variant = primary, size = md, @click = ...)",
        summary: "Themed interactive button (`iney_ui::button`). Supports reactive labels, `@click_async`, custom colors, and children.",
        example: "button(@t(\"actions.save\"), variant = primary, @click = save())",
        snippet: "button(${1:\"Action\"}, variant = ${2|primary,secondary,ghost,danger|}, @click = $3)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "label: &str | @String",
            doc: "Button label text or `@t(\"key\")`.",
        }],
        specific_props: BUTTON_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "async_button",
        category: TagCategory::Ui,
        signature: "async_button(label, loading_label?, variant?, size?, @click_async = ...)",
        summary: "Button with built-in async loading state (`iney_ui::async_button`).",
        example: "async_button(\"Deploy\", loading_label = \"Deploying...\", @click_async = deploy().await)",
        snippet: "async_button(\"${1:Run}\", loading_label = \"${2:Working...}\", @click_async = { $3 })$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "label: &str",
            doc: "Idle button label.",
        }],
        specific_props: BUTTON_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "action_button",
        category: TagCategory::Ui,
        signature: "action_button(label, action = handle, loading_label?, variant?, size?)",
        summary: "Button bound to an `AsyncAction` handle (`iney_ui::action_button`).",
        example: "action_button(\"Sync\", action = sync_action, variant = primary)",
        snippet: "action_button(\"${1:Run}\", action = ${2:action})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "label: &str",
                doc: "Idle button label.",
            },
            ParamDoc {
                label: "action: AsyncAction",
                doc: "Bound `AsyncAction` handle.",
            },
        ],
        specific_props: ACTION_BUTTON_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "icon_button",
        category: TagCategory::Ui,
        signature: "icon_button(glyph, aria_label?, @click = ...)",
        summary: "Compact glyph icon button (`iney_ui::icon_button`).",
        example: "icon_button(\"×\", aria_label = \"Close\", @click = close())",
        snippet: "icon_button(\"${1:×}\", aria_label = \"${2:Close}\", @click = $3)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "glyph: &str",
                doc: "Glyph string.",
            },
            ParamDoc {
                label: "aria_label?: &str",
                doc: "Accessible label.",
            },
        ],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "icon",
        category: TagCategory::Ui,
        signature: "icon(Icon | @expr, size = 16px, color = $text, muted?)",
        summary: "Pure-vector geometric icon (`iney_ui::icon` / `icon_colored` / `icon_reactive`). Accepts bare `Icon` variant names like `Search`.",
        example: "icon(Search, size = 14px, color = @if active { $accent } else { $text_muted })",
        snippet: "icon(${1:Search}, size = ${2:16px})$0",
        accepts_children: false,
        first_arg_is_icon: true,
        pos_params: &[
            ParamDoc {
                label: "kind: Icon | @Icon",
                doc: "Bare `Icon` variant (e.g. `Search`), variable, or reactive `@expr`.",
            },
            ParamDoc {
                label: "size?: px",
                doc: "Optional positional size (prefer `size = 16px`).",
            },
        ],
        specific_props: ICON_PROPS,
        extra_flags: &["muted"],
        extra_events: &[],
    },
    TagSpec {
        name: "tool_button",
        category: TagCategory::Ui,
        signature: "tool_button(Icon | @expr, aria_label = \"...\", tooltip?, @click = ...)",
        summary: "Compact ghost toolbar vector icon button (`iney_ui::tool_button` / `tool_button_reactive`).",
        example: "tool_button(Plus, aria_label = \"New file\", tooltip = @t(\"actions.new_file\"), @click = new_file())",
        snippet: "tool_button(${1:Plus}, aria_label = \"${2:Action}\", @click = $3)$0",
        accepts_children: false,
        first_arg_is_icon: true,
        pos_params: &[
            ParamDoc {
                label: "kind: Icon | @Icon",
                doc: "Bare `Icon` variant or reactive `@expr`.",
            },
            ParamDoc {
                label: "aria_label?: &str",
                doc: "Accessible name (or `aria_label = ...`).",
            },
        ],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "tool_button_toggle",
        category: TagCategory::Ui,
        signature: "tool_button_toggle(Icon, aria_label = \"...\", bind = sig | active = @bool, @click?)",
        summary: "Toggleable ghost toolbar icon button (`iney_ui::tool_button_toggle`). Supports two-way `bind = sig`.",
        example: "tool_button_toggle(SidebarLeft, aria_label = \"Toggle Sidebar\", bind = ws.sidebar_open)",
        snippet: "tool_button_toggle(${1:SidebarLeft}, aria_label = \"${2:Toggle}\", bind = ${3:sig})$0",
        accepts_children: false,
        first_arg_is_icon: true,
        pos_params: &[
            ParamDoc {
                label: "kind: Icon",
                doc: "Bare `Icon` variant or expression.",
            },
            ParamDoc {
                label: "aria_label?: &str",
                doc: "Accessible name.",
            },
        ],
        specific_props: TOOL_BUTTON_TOGGLE_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "hairline",
        category: TagCategory::Ui,
        signature: "hairline(vertical?, alpha?)",
        summary: "Crisp 1px theme-aware horizontal or vertical hairline separator.",
        example: "hairline()\nhairline(vertical, alpha = 0.65)",
        snippet: "hairline($1)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "vertical?",
            doc: "Optional bare flag `vertical` / `v` for a vertical 1px line.",
        }],
        specific_props: HAIRLINE_PROPS,
        extra_flags: &["vertical", "v"],
        extra_events: &[],
    },
    TagSpec {
        name: "badge",
        category: TagCategory::Ui,
        signature: "badge(label, accent?)",
        summary: "Compact themed status pill (`iney_ui::badge`).",
        example: "badge(\"Rust\", accent)",
        snippet: "badge(${1:\"Label\"}$2)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "label: &str",
                doc: "Badge label.",
            },
            ParamDoc {
                label: "accent?: bool",
                doc: "Optional bare flag `accent` or `accent = true`.",
            },
        ],
        specific_props: BADGE_PROPS,
        extra_flags: &["accent"],
        extra_events: &[],
    },
    TagSpec {
        name: "checkbox",
        category: TagCategory::Ui,
        signature: "checkbox(label, bind = sig)",
        summary: "Themed boolean checkbox bound to `Signal<bool>` (`iney_ui::checkbox`).",
        example: "checkbox(\"Auto-save\", bind = auto_save)",
        snippet: "checkbox(\"${1:Label}\", bind = ${2:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "label: &str",
                doc: "Checkbox label.",
            },
            ParamDoc {
                label: "sig?: Signal<bool>",
                doc: "Bound signal (or `bind = sig`).",
            },
        ],
        specific_props: CHECKBOX_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "switch",
        category: TagCategory::Ui,
        signature: "switch(label, bind = sig)",
        summary: "Themed toggle switch bound to `Signal<bool>` (`iney_ui::switch`).",
        example: "switch(\"Minimap\", bind = ws.minimap_open)",
        snippet: "switch(\"${1:Label}\", bind = ${2:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "label: &str",
                doc: "Switch label.",
            },
            ParamDoc {
                label: "sig?: Signal<bool>",
                doc: "Bound signal (or `bind = sig`).",
            },
        ],
        specific_props: SWITCH_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "slider",
        category: TagCategory::Ui,
        signature: "slider(label, min = 0.0, max = 100.0, step = 1.0, bind = sig)",
        summary: "Themed continuous range slider bound to `Signal<f32>` (`iney_ui::slider`).",
        example: "slider(\"Font Size\", min = 10.0, max = 24.0, step = 1.0, bind = font_size)",
        snippet: "slider(\"${1:Label}\", min = ${2:0.0}, max = ${3:100.0}, bind = ${4:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "label: &str",
                doc: "Slider label.",
            },
            ParamDoc {
                label: "sig?: Signal<f32>",
                doc: "Bound signal (or `bind = sig`).",
            },
        ],
        specific_props: SLIDER_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "progress",
        category: TagCategory::Ui,
        signature: "progress(sig | value = sig)",
        summary: "Determinate themed linear progress bar (`iney_ui::progress`).",
        example: "progress(download_pct)",
        snippet: "progress(${1:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "value: Signal<f32>",
            doc: "Progress signal (`0.0..=1.0`).",
        }],
        specific_props: PROGRESS_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "progress_ring",
        category: TagCategory::Ui,
        signature: "progress_ring(sig | value = sig)",
        summary: "Determinate circular progress ring (`iney_ui::progress_ring`).",
        example: "progress_ring(upload_pct)",
        snippet: "progress_ring(${1:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "value: Signal<f32>",
            doc: "Progress signal (`0.0..=1.0`).",
        }],
        specific_props: PROGRESS_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "divider",
        category: TagCategory::Ui,
        signature: "divider(label?)",
        summary: "Themed horizontal divider with optional centered label (`iney_ui::divider`).",
        example: "divider(\"Appearance\")",
        snippet: "divider($1)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "label?: &str",
            doc: "Optional centered label.",
        }],
        specific_props: DIVIDER_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "kbd",
        category: TagCategory::Ui,
        signature: "kbd(keys)",
        summary: "Keyboard shortcut keycap pill (`iney_ui::kbd`).",
        example: "kbd(\"Ctrl+P\")",
        snippet: "kbd(\"${1:Ctrl+P}\")$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "keys: &str",
            doc: "Shortcut display text.",
        }],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "search_input",
        category: TagCategory::Ui,
        signature: "search_input(placeholder, bind = sig)",
        summary: "Themed search box with leading icon & clear button (`iney_ui::search_input`).",
        example: "search_input(\"Search...\", bind = query)",
        snippet: "search_input(\"${1:Search...}\", bind = ${2:query})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "placeholder: &str",
                doc: "Placeholder text.",
            },
            ParamDoc {
                label: "query?: Signal<String>",
                doc: "Bound search query (or `bind = sig`).",
            },
        ],
        specific_props: SEARCH_INPUT_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "chip",
        category: TagCategory::Ui,
        signature: "chip(label, bind = sig)",
        summary: "Selectable filter chip (`iney_ui::chip`).",
        example: "chip(\"Errors\", bind = show_errors)",
        snippet: "chip(\"${1:Filter}\", bind = ${2:sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[
            ParamDoc {
                label: "label: &str",
                doc: "Chip label.",
            },
            ParamDoc {
                label: "selected?: Signal<bool>",
                doc: "Bound boolean signal (or `bind = sig`).",
            },
        ],
        specific_props: CHIP_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "scroll_area",
        category: TagCategory::Ui,
        signature: "scroll_area(...)",
        summary: "Themed scroll viewport with overlay scrollbar (`iney_ui::scroll_area`).",
        example: "scroll_area(grow)\n    col(gap = 6px)",
        snippet: "scroll_area($1)$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: &[],
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "tab_bar",
        category: TagCategory::Ui,
        signature: "tab_bar(tabs = sig, active = sig, @select(id) = ..., @close(id) = ..., @detach(id)?)",
        summary: "Themed IDE tab bar with close & window-detach callbacks (`iney_ui::tab_bar`).",
        example: "tab_bar(tabs = ws.tabs, active = ws.active_id, @select(id) = ws.open(id), @close(id) = ws.close(id))",
        snippet: "tab_bar(tabs = ${1:tabs}, active = ${2:active}, @select(${3:id}) = $4, @close(${5:id}) = $6)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: TAB_BAR_PROPS,
        extra_flags: &[],
        extra_events: TAB_BAR_EVENTS,
    },
    TagSpec {
        name: "tree_view",
        category: TagCategory::Ui,
        signature: "tree_view(roots = sig, state = st, @activate(id) = ...)",
        summary: "Nested collapsible tree view (`iney_ui::tree_view`).",
        example: "tree_view(roots = ws.tree_roots, state = ws.tree_state.clone(), @activate(id) = ws.open(id))",
        snippet: "tree_view(roots = ${1:roots}, state = ${2:state}, @activate(${3:id}) = $4)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: TREE_VIEW_PROPS,
        extra_flags: &[],
        extra_events: TREE_VIEW_EVENTS,
    },
    TagSpec {
        name: "tree_view_flat",
        category: TagCategory::Ui,
        signature: "tree_view_flat(roots = sig, state = st, @activate(id) = ...)",
        summary: "High-performance flattened virtualized tree view (`iney_ui::tree_view_flat`).",
        example: "tree_view_flat(roots = ws.tree_roots, state = ws.tree_state.clone(), @activate(id) = ws.open(id))",
        snippet: "tree_view_flat(roots = ${1:roots}, state = ${2:state}, @activate(${3:id}) = $4)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: TREE_VIEW_PROPS,
        extra_flags: &[],
        extra_events: TREE_VIEW_EVENTS,
    },
    TagSpec {
        name: "code_editor",
        category: TagCategory::Ui,
        signature: "code_editor(state, minimap?, font_size?, auto_close?, tab_spaces?, config?, @context_menu(pos)?)",
        summary: "Native GPU-rendered code editor widget with syntax highlighting & minimap (`iney_ui::code_editor`).",
        example: "code_editor(&ed, minimap = ws.minimap, font_size = ws.font_size)",
        snippet: "code_editor(${1:&state})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "state: &CodeEditorState",
            doc: "Code editor document state.",
        }],
        specific_props: CODE_EDITOR_PROPS,
        extra_flags: &[],
        extra_events: CODE_EDITOR_EVENTS,
    },
    TagSpec {
        name: "context_menu",
        category: TagCategory::Ui,
        signature: "context_menu(state = ctx_menu_state)",
        summary: "Cursor-anchored right-click context menu overlay with icons, shortcuts, separators, and nested submenus (`iney_ui::context_menu`).",
        example: "context_menu(state = ws.context_menu)",
        snippet: "context_menu(state = ${1:ws.context_menu})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "state: ContextMenuState",
            doc: "Reactive context menu controller.",
        }],
        specific_props: CONTEXT_MENU_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "split",
        category: TagCategory::Ui,
        signature: "split(orientation = horizontal | vertical, size = sig, first_open?, second_open?, ...)",
        summary: "Resizable (optionally collapsible) 2-pane splitter (`iney_ui::resizable_split`). Requires exactly 2 indented children.",
        example: "split(orientation = vertical, size = height_sig, second_open = panel_open)\n    @view top\n    @view bottom",
        snippet: "split(orientation = ${1|horizontal,vertical|}, size = ${2:size_sig})$0",
        accepts_children: true,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "orientation?",
            doc: "Optional bare `vertical` / `v` shorthand.",
        }],
        specific_props: SPLIT_PROPS,
        extra_flags: &["vertical", "v", "horizontal", "h"],
        extra_events: &[],
    },
    TagSpec {
        name: "breadcrumb",
        category: TagCategory::Ui,
        signature: "breadcrumb(items)",
        summary: "Path / hierarchy breadcrumb trail (`iney_ui::breadcrumb`).",
        example: "breadcrumb(bc.parts)",
        snippet: "breadcrumb(${1:items})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[ParamDoc {
            label: "items: Vec<BreadcrumbItem>",
            doc: "Breadcrumb segments.",
        }],
        specific_props: BREADCRUMB_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "command_palette",
        category: TagCategory::Ui,
        signature: "command_palette(open = sig, items = sig, labels?)",
        summary: "Fuzzy-searchable command palette overlay (`iney_ui::command_palette_dynamic_localized`).",
        example: "command_palette(open = ws.palette_open, items = ws.commands)",
        snippet: "command_palette(open = ${1:open_sig}, items = ${2:items_sig})$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: COMMAND_PALETTE_PROPS,
        extra_flags: &[],
        extra_events: &[],
    },
    TagSpec {
        name: "file_dialog",
        category: TagCategory::Ui,
        signature: "file_dialog(config = sig, open = sig, @result(res) = ...)",
        summary: "In-app native-styled file/folder picker dialog (`iney_ui::file_dialog`).",
        example: "file_dialog(config = ws.dialog_cfg, open = ws.dialog_open, @result(p) = ws.handle_pick(p))",
        snippet: "file_dialog(config = ${1:cfg_sig}, open = ${2:open_sig}, @result(${3:res}) = $4)$0",
        accepts_children: false,
        first_arg_is_icon: false,
        pos_params: &[],
        specific_props: FILE_DIALOG_PROPS,
        extra_flags: &[],
        extra_events: FILE_DIALOG_EVENTS,
    },
];

// =========================================================================
// Keywords & directives
// =========================================================================

pub const KEYWORDS: &[KeywordSpec] = &[
    KeywordSpec {
        name: "pub component",
        summary: "Declare a public reusable `.iney` component compiled via `include_component!`.",
        snippet: "pub component ${1:Name}(${2:})\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "component",
        summary: "Declare a reusable `.iney` component.",
        snippet: "component ${1:Name}(${2:})\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "state",
        summary: "Create a local reactive `Signal<T>` (`state x = init`). Bare reads track in `@...`, bare writes (`x = v`) call `.set(v)` in events.",
        snippet: "state ${1:name} = ${2:false}$0",
        is_directive: false,
    },
    KeywordSpec {
        name: "signal",
        summary: "Alias an existing `Signal<T>` handle into reactive sugar scope (`signal mode = ws.mode`).",
        snippet: "signal ${1:name} = ${2:expr}$0",
        is_directive: false,
    },
    KeywordSpec {
        name: "computed",
        summary: "Zero-cost derived reactive closure (`computed active = open && mode == target`).",
        snippet: "computed ${1:name} = ${2:expr}$0",
        is_directive: false,
    },
    KeywordSpec {
        name: "memo",
        summary: "Cached reactive `Memo<T>` (`memo total = a + b`) that only notifies on change.",
        snippet: "memo ${1:name} = ${2:expr}$0",
        is_directive: false,
    },
    KeywordSpec {
        name: "let",
        summary: "Local Rust binding scoped to the surrounding `.iney` block.",
        snippet: "let ${1:name} = ${2:expr}$0",
        is_directive: false,
    },
    KeywordSpec {
        name: "when",
        summary: "Reactive visibility block (`visible_when`). Keeps DOM mounted with O(1) toggle.",
        snippet: "when ${1:cond}\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "if",
        summary: "Static build-time conditional branch.",
        snippet: "if ${1:cond}\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "else",
        summary: "Fallback branch for `if` or `@if`.",
        snippet: "else\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "for",
        summary: "Static build-time child loop (`for item in iter`).",
        snippet: "for ${1:item} in ${2:items}\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "empty",
        summary: "Fallback children block for `@for` when the list is empty.",
        snippet: "empty\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "slot",
        summary: "Named slot child passed to a custom component (`slot header`).",
        snippet: "slot ${1:name}\n    $0",
        is_directive: false,
    },
    KeywordSpec {
        name: "@for",
        summary: "Reactive keyed list (`@for item in expr [when guard]`) with optional `empty` fallback. Sole child attaches zero-wrapper!",
        snippet: "@for ${1:item} in ${2:items}\n    $0",
        is_directive: true,
    },
    KeywordSpec {
        name: "@if",
        summary: "Reactive conditional UI subtree (`@if cond` or `@if let Some(x) = expr`) with `else if` / `else`.",
        snippet: "@if ${1:cond}\n    $0",
        is_directive: true,
    },
    KeywordSpec {
        name: "@match",
        summary: "Reactive pattern-matching UI subtree (`@match expr` with `Pat =>` indented arms).",
        snippet: "@match ${1:expr}\n    ${2:_} =>\n        $0",
        is_directive: true,
    },
    KeywordSpec {
        name: "@view",
        summary: "Splice an existing `View` or `Component` expression directly into the tree.",
        snippet: "@view ${1:expr}$0",
        is_directive: true,
    },
    KeywordSpec {
        name: "@children",
        summary: "Splice a `Vec<View>` children collection into the enclosing container.",
        snippet: "@children ${1:children}$0",
        is_directive: true,
    },
    KeywordSpec {
        name: "@t",
        summary: "Reactive i18n translation lookup (`@t(\"key\")` or `@t(\"key\", count = n)`).",
        snippet: "@t(\"${1:key}\")$0",
        is_directive: true,
    },
];

// =========================================================================
// Pure-vector `Icon` variants (all 46 variants from `crates/iney-ui/src/icons.rs`)
// =========================================================================

pub const ICONS: &[IconSpec] = &[
    IconSpec {
        name: "Files",
        summary: "Stacked documents / File Explorer icon.",
    },
    IconSpec {
        name: "Search",
        summary: "Magnifying glass search icon.",
    },
    IconSpec {
        name: "Symbols",
        summary: "Document outline / code symbols icon.",
    },
    IconSpec {
        name: "SidebarLeft",
        summary: "Toggle left sidebar pane icon.",
    },
    IconSpec {
        name: "PanelBottom",
        summary: "Toggle bottom panel pane icon.",
    },
    IconSpec {
        name: "Minimap",
        summary: "Toggle editor minimap icon.",
    },
    IconSpec {
        name: "Minimize",
        summary: "Window minimize dash icon.",
    },
    IconSpec {
        name: "Maximize",
        summary: "Window maximize square icon.",
    },
    IconSpec {
        name: "Close",
        summary: "Close / dismiss `×` icon.",
    },
    IconSpec {
        name: "PopOut",
        summary: "Detach / open in new window icon.",
    },
    IconSpec {
        name: "ChevronRight",
        summary: "Collapsed chevron pointing right.",
    },
    IconSpec {
        name: "ChevronDown",
        summary: "Expanded chevron pointing down.",
    },
    IconSpec {
        name: "ChevronLeft",
        summary: "Chevron pointing left.",
    },
    IconSpec {
        name: "ArrowLeft",
        summary: "Left navigation arrow.",
    },
    IconSpec {
        name: "ArrowRight",
        summary: "Right navigation arrow.",
    },
    IconSpec {
        name: "ArrowUp",
        summary: "Up navigation arrow.",
    },
    IconSpec {
        name: "ArrowDown",
        summary: "Down navigation arrow.",
    },
    IconSpec {
        name: "Refresh",
        summary: "Circular refresh / reload arrow.",
    },
    IconSpec {
        name: "Eye",
        summary: "Visible / preview eye icon.",
    },
    IconSpec {
        name: "EyeOff",
        summary: "Hidden / crossed-out eye icon.",
    },
    IconSpec {
        name: "Replace",
        summary: "Find & replace icon.",
    },
    IconSpec {
        name: "Sun",
        summary: "Light theme sun icon.",
    },
    IconSpec {
        name: "Moon",
        summary: "Dark theme crescent moon icon.",
    },
    IconSpec {
        name: "Contrast",
        summary: "High-contrast accessibility icon.",
    },
    IconSpec {
        name: "Globe",
        summary: "Language / locale selector globe icon.",
    },
    IconSpec {
        name: "Plus",
        summary: "Add / create new `+` icon.",
    },
    IconSpec {
        name: "Minus",
        summary: "Remove / zoom out `-` icon.",
    },
    IconSpec {
        name: "Save",
        summary: "Save file floppy icon.",
    },
    IconSpec {
        name: "Check",
        summary: "Checkmark / confirmed icon.",
    },
    IconSpec {
        name: "Folder",
        summary: "Closed folder icon.",
    },
    IconSpec {
        name: "FolderOpen",
        summary: "Open folder icon.",
    },
    IconSpec {
        name: "FolderPlus",
        summary: "Create new folder icon.",
    },
    IconSpec {
        name: "Home",
        summary: "Home directory / screen icon.",
    },
    IconSpec {
        name: "Download",
        summary: "Download icon.",
    },
    IconSpec {
        name: "Image",
        summary: "Image / picture icon.",
    },
    IconSpec {
        name: "File",
        summary: "Generic file icon.",
    },
    IconSpec {
        name: "FileCode",
        summary: "Source code file icon.",
    },
    IconSpec {
        name: "FileRust",
        summary: "Rust `.rs` file icon.",
    },
    IconSpec {
        name: "FileDiamond",
        summary: "`.iney` template file diamond icon.",
    },
    IconSpec {
        name: "FileBraces",
        summary: "JSON / structured data file icon.",
    },
    IconSpec {
        name: "FileSliders",
        summary: "Configuration / TOML file icon.",
    },
    IconSpec {
        name: "HardDrive",
        summary: "Disk / storage drive icon.",
    },
    IconSpec {
        name: "ErrorCircle",
        summary: "Diagnostic error circle icon.",
    },
    IconSpec {
        name: "WarningTriangle",
        summary: "Diagnostic warning triangle icon.",
    },
    IconSpec {
        name: "InfoCircle",
        summary: "Informational circle icon.",
    },
    IconSpec {
        name: "Terminal",
        summary: "Integrated PTY terminal prompt icon.",
    },
    IconSpec {
        name: "Settings",
        summary: "Settings / preferences gear icon.",
    },
    IconSpec {
        name: "Pin",
        summary: "Pin tab or item icon.",
    },
    IconSpec {
        name: "PinOff",
        summary: "Unpin tab or item icon.",
    },
    IconSpec {
        name: "Copy",
        summary: "Copy to clipboard icon.",
    },
    IconSpec {
        name: "Cut",
        summary: "Cut selection scissors icon.",
    },
    IconSpec {
        name: "Paste",
        summary: "Paste from clipboard icon.",
    },
    IconSpec {
        name: "Trash",
        summary: "Delete / trash bin icon.",
    },
    IconSpec {
        name: "Edit",
        summary: "Rename / edit pencil icon.",
    },
    IconSpec {
        name: "FilePlus",
        summary: "Create new file icon.",
    },
    IconSpec {
        name: "ExternalLink",
        summary: "Open in new window / external link icon.",
    },
    IconSpec {
        name: "Sliders",
        summary: "Adjustments / sliders icon.",
    },
    IconSpec {
        name: "Puzzle",
        summary: "Plugins / extensions puzzle piece icon.",
    },
    IconSpec {
        name: "Database",
        summary: "SQLite / database cylinder icon.",
    },
    IconSpec {
        name: "Code",
        summary: "Code brackets icon.",
    },
];

// =========================================================================
// Lookup helpers
// =========================================================================

pub fn find_tag(name: &str) -> Option<&'static TagSpec> {
    static MAP: OnceLock<HashMap<&'static str, &'static TagSpec>> = OnceLock::new();
    MAP.get_or_init(|| TAGS.iter().map(|t| (t.name, t)).collect())
        .get(name)
        .copied()
}

pub fn find_theme_token(name: &str) -> Option<&'static ThemeTokenSpec> {
    static MAP: OnceLock<HashMap<&'static str, &'static ThemeTokenSpec>> = OnceLock::new();
    MAP.get_or_init(|| THEME_TOKENS.iter().map(|t| (t.name, t)).collect())
        .get(name)
        .copied()
}

pub fn find_flag(name: &str) -> Option<&'static FlagSpec> {
    static MAP: OnceLock<HashMap<&'static str, &'static FlagSpec>> = OnceLock::new();
    MAP.get_or_init(|| BARE_FLAGS.iter().map(|f| (f.name, f)).collect())
        .get(name)
        .copied()
}

pub fn find_icon(name: &str) -> Option<&'static IconSpec> {
    static MAP: OnceLock<HashMap<&'static str, &'static IconSpec>> = OnceLock::new();
    MAP.get_or_init(|| ICONS.iter().map(|i| (i.name, i)).collect())
        .get(name)
        .copied()
}

pub fn find_keyword(name: &str) -> Option<&'static KeywordSpec> {
    static MAP: OnceLock<HashMap<&'static str, &'static KeywordSpec>> = OnceLock::new();
    MAP.get_or_init(|| KEYWORDS.iter().map(|k| (k.name, k)).collect())
        .get(name)
        .copied()
}

pub fn find_event(tag: Option<&str>, name: &str) -> Option<&'static EventSpec> {
    static COMMON: OnceLock<HashMap<&'static str, &'static EventSpec>> = OnceLock::new();
    if let Some(t) = tag.and_then(find_tag)
        && let Some(ev) = t.extra_events.iter().find(|e| e.name == name)
    {
        return Some(ev);
    }
    COMMON
        .get_or_init(|| SHORT_EVENTS.iter().map(|e| (e.name, e)).collect())
        .get(name)
        .copied()
}

pub fn find_prop(tag: Option<&str>, name: &str) -> Option<&'static PropSpec> {
    static COMMON: OnceLock<HashMap<&'static str, &'static PropSpec>> = OnceLock::new();
    if let Some(t) = tag.and_then(find_tag)
        && let Some(p) = t.specific_props.iter().find(|p| p.name == name)
    {
        return Some(p);
    }
    COMMON
        .get_or_init(|| COMMON_PROPS.iter().map(|p| (p.name, p)).collect())
        .get(name)
        .copied()
}

/// Returns whether `flag` is valid as a bare positional flag on `tag`.
pub fn is_valid_flag_for_tag(tag: Option<&str>, flag: &str) -> bool {
    if find_flag(flag).is_some() {
        return true;
    }
    tag.and_then(find_tag)
        .is_some_and(|t| t.extra_flags.contains(&flag))
}

/// Simple Levenshtein edit distance for "did you mean ...?" diagnostics & quick-fixes.
pub fn find_closest<'a>(
    needle: &str,
    candidates: impl Iterator<Item = &'a str>,
) -> Option<&'a str> {
    let mut best: Option<(&'a str, usize)> = None;
    let max_dist = if needle.len() <= 3 { 1 } else { 2 };
    let needle_chars: Vec<char> = needle.chars().collect();
    let mut prev = Vec::new();
    let mut curr = Vec::new();
    for cand in candidates {
        // Fast lower-bound prune by byte/char length difference before running DP.
        let cand_len = if cand.is_ascii() {
            cand.len()
        } else {
            cand.chars().count()
        };
        if needle_chars.len().abs_diff(cand_len) > max_dist {
            continue;
        }
        let d = edit_distance_chars(&needle_chars, cand, &mut prev, &mut curr);
        if d <= max_dist && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((cand, d));
            if d == 0 {
                break;
            }
        }
    }
    best.map(|(c, _)| c)
}

fn edit_distance_chars(
    a: &[char],
    b_str: &str,
    prev: &mut Vec<usize>,
    curr: &mut Vec<usize>,
) -> usize {
    let b_len = if b_str.is_ascii() {
        b_str.len()
    } else {
        b_str.chars().count()
    };
    prev.clear();
    prev.extend(0..=b_len);
    curr.resize(b_len + 1, 0);
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, cb) in b_str.chars().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(prev, curr);
    }
    prev[b_len]
}
