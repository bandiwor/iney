//! Pure-vector, DPI-aware geometric icon library (`Icon`, `icon`, `icon_muted`, `icon_colored`,
//! `icon_reactive`) built directly on `iney-core::canvas` + `VectorPath`.
//!
//! Every icon is plotted on a unified `16×16` grid with consistent `1.5px` optical stroke weight,
//! 4x supersampled anti-aliasing, automatic GPU atlas caching (`0.0%` idle CPU), and reactive
//! theme/state color tinting — eliminating OS emoji and Unicode fallback mismatches completely.

use std::collections::HashMap;
use std::rc::Rc;

use iney_core::{CanvasContext, IntoReactive, LineCap, StrokeStyle, VectorPath, View, canvas};
use iney_math::{Color, Point, Rect};
use iney_reactive::{Memo, ReadSignal, Signal, try_use_context};

use crate::theme::Theme;

/// Semantic geometric vector icon catalog for native desktop & mobile UI chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Files,
    Search,
    Symbols,
    SidebarLeft,
    PanelBottom,
    Minimap,
    Minimize,
    Maximize,
    Close,
    PopOut,
    ChevronRight,
    ChevronDown,
    ChevronLeft,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Refresh,
    Eye,
    EyeOff,
    Replace,
    Sun,
    Moon,
    Contrast,
    Globe,
    Plus,
    Minus,
    Save,
    Check,
    Folder,
    FolderOpen,
    FolderPlus,
    Home,
    Download,
    Image,
    File,
    FileCode,
    FileRust,
    FileDiamond,
    FileBraces,
    FileSliders,
    HardDrive,
    ErrorCircle,
    WarningTriangle,
    InfoCircle,
    Terminal,
    Settings,
    Pin,
    PinOff,
    Copy,
    Cut,
    Paste,
    Trash,
    Edit,
    FilePlus,
    ExternalLink,
    Sliders,
    Puzzle,
    Database,
    Code,
}

impl Icon {
    /// Total number of built-in [`Icon`] variants (for O(1) direct array indexing).
    pub const COUNT: usize = 60;

    /// Canonical variant name (also accepted as an [`IconRegistry`] override key).
    #[must_use]
    pub const fn canonical_name(self) -> &'static str {
        match self {
            Self::Files => "Files",
            Self::Search => "Search",
            Self::Symbols => "Symbols",
            Self::SidebarLeft => "SidebarLeft",
            Self::PanelBottom => "PanelBottom",
            Self::Minimap => "Minimap",
            Self::Minimize => "Minimize",
            Self::Maximize => "Maximize",
            Self::Close => "Close",
            Self::PopOut => "PopOut",
            Self::ChevronRight => "ChevronRight",
            Self::ChevronDown => "ChevronDown",
            Self::ChevronLeft => "ChevronLeft",
            Self::ArrowLeft => "ArrowLeft",
            Self::ArrowRight => "ArrowRight",
            Self::ArrowUp => "ArrowUp",
            Self::ArrowDown => "ArrowDown",
            Self::Refresh => "Refresh",
            Self::Eye => "Eye",
            Self::EyeOff => "EyeOff",
            Self::Replace => "Replace",
            Self::Sun => "Sun",
            Self::Moon => "Moon",
            Self::Contrast => "Contrast",
            Self::Globe => "Globe",
            Self::Plus => "Plus",
            Self::Minus => "Minus",
            Self::Save => "Save",
            Self::Check => "Check",
            Self::Folder => "Folder",
            Self::FolderOpen => "FolderOpen",
            Self::FolderPlus => "FolderPlus",
            Self::Home => "Home",
            Self::Download => "Download",
            Self::Image => "Image",
            Self::File => "File",
            Self::FileCode => "FileCode",
            Self::FileRust => "FileRust",
            Self::FileDiamond => "FileDiamond",
            Self::FileBraces => "FileBraces",
            Self::FileSliders => "FileSliders",
            Self::HardDrive => "HardDrive",
            Self::ErrorCircle => "ErrorCircle",
            Self::WarningTriangle => "WarningTriangle",
            Self::InfoCircle => "InfoCircle",
            Self::Terminal => "Terminal",
            Self::Settings => "Settings",
            Self::Pin => "Pin",
            Self::PinOff => "PinOff",
            Self::Copy => "Copy",
            Self::Cut => "Cut",
            Self::Paste => "Paste",
            Self::Trash => "Trash",
            Self::Edit => "Edit",
            Self::FilePlus => "FilePlus",
            Self::ExternalLink => "ExternalLink",
            Self::Sliders => "Sliders",
            Self::Puzzle => "Puzzle",
            Self::Database => "Database",
            Self::Code => "Code",
        }
    }

    /// Parses an icon name case-insensitively (supports `PascalCase`, `snake_case`, and `ui.*`).
    #[must_use]
    pub fn from_name(raw: &str) -> Option<Self> {
        let norm = raw
            .trim()
            .strip_prefix("ui.")
            .unwrap_or(raw.trim())
            .to_ascii_lowercase()
            .replace(['-', '_'], "");
        match norm.as_str() {
            "files" => Some(Self::Files),
            "search" => Some(Self::Search),
            "symbols" => Some(Self::Symbols),
            "sidebarleft" | "sidebar" => Some(Self::SidebarLeft),
            "panelbottom" | "panel" => Some(Self::PanelBottom),
            "minimap" => Some(Self::Minimap),
            "minimize" => Some(Self::Minimize),
            "maximize" => Some(Self::Maximize),
            "close" | "x" => Some(Self::Close),
            "popout" => Some(Self::PopOut),
            "chevronright" => Some(Self::ChevronRight),
            "chevrondown" => Some(Self::ChevronDown),
            "chevronleft" => Some(Self::ChevronLeft),
            "arrowleft" => Some(Self::ArrowLeft),
            "arrowright" => Some(Self::ArrowRight),
            "arrowup" => Some(Self::ArrowUp),
            "arrowdown" => Some(Self::ArrowDown),
            "refresh" | "reload" => Some(Self::Refresh),
            "eye" => Some(Self::Eye),
            "eyeoff" => Some(Self::EyeOff),
            "replace" => Some(Self::Replace),
            "sun" => Some(Self::Sun),
            "moon" => Some(Self::Moon),
            "contrast" => Some(Self::Contrast),
            "globe" | "locale" => Some(Self::Globe),
            "plus" | "add" => Some(Self::Plus),
            "minus" => Some(Self::Minus),
            "save" => Some(Self::Save),
            "check" => Some(Self::Check),
            "folder" => Some(Self::Folder),
            "folderopen" => Some(Self::FolderOpen),
            "folderplus" => Some(Self::FolderPlus),
            "home" => Some(Self::Home),
            "download" => Some(Self::Download),
            "image" => Some(Self::Image),
            "file" => Some(Self::File),
            "filecode" => Some(Self::FileCode),
            "filerust" | "rust" => Some(Self::FileRust),
            "filediamond" | "iney" => Some(Self::FileDiamond),
            "filebraces" | "json" => Some(Self::FileBraces),
            "filesliders" | "toml" => Some(Self::FileSliders),
            "harddrive" => Some(Self::HardDrive),
            "errorcircle" | "error" => Some(Self::ErrorCircle),
            "warningtriangle" | "warning" => Some(Self::WarningTriangle),
            "infocircle" | "info" => Some(Self::InfoCircle),
            "terminal" => Some(Self::Terminal),
            "settings" | "gear" => Some(Self::Settings),
            "pin" => Some(Self::Pin),
            "pinoff" => Some(Self::PinOff),
            "copy" => Some(Self::Copy),
            "cut" => Some(Self::Cut),
            "paste" => Some(Self::Paste),
            "trash" | "delete" => Some(Self::Trash),
            "edit" | "rename" => Some(Self::Edit),
            "fileplus" => Some(Self::FilePlus),
            "externallink" => Some(Self::ExternalLink),
            "sliders" => Some(Self::Sliders),
            "puzzle" | "extensions" | "plugin" => Some(Self::Puzzle),
            "database" | "db" => Some(Self::Database),
            "code" => Some(Self::Code),
            _ => None,
        }
    }
}

/// Pre-parsed SVG path command stored in normalized `view_box` coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SvgCmd {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    QuadTo(f32, f32, f32, f32),
    CubicTo(f32, f32, f32, f32, f32, f32),
    Close,
}

/// One vector path layer inside an [`SvgIcon`] (stroked or filled).
#[derive(Debug, Clone, PartialEq)]
pub struct SvgLayer {
    pub commands: Vec<SvgCmd>,
    pub fill: bool,
    pub stroke_width: f32,
}

/// Pure-vector custom icon parsed once from SVG path strings and cached on GPU like native icons.
#[derive(Debug, Clone, PartialEq)]
pub struct SvgIcon {
    pub view_box: f32,
    pub layers: Vec<SvgLayer>,
}

impl SvgIcon {
    /// Compiles a single-path stroked SVG icon (`d="..."`) on `view_box` (typically `24.0` or `16.0`).
    #[must_use]
    pub fn stroked(view_box: f32, stroke_width: f32, path_d: &str) -> Self {
        Self {
            view_box: view_box.max(1.0),
            layers: vec![SvgLayer {
                commands: parse_svg_path(path_d),
                fill: false,
                stroke_width: stroke_width.max(0.5),
            }],
        }
    }

    /// Compiles a single-path filled SVG icon (`d="..."`) on `view_box`.
    #[must_use]
    pub fn filled(view_box: f32, path_d: &str) -> Self {
        Self {
            view_box: view_box.max(1.0),
            layers: vec![SvgLayer {
                commands: parse_svg_path(path_d),
                fill: true,
                stroke_width: 0.0,
            }],
        }
    }

    /// Appends another stroked layer to this icon.
    pub fn with_stroke_layer(mut self, stroke_width: f32, path_d: &str) -> Self {
        self.layers.push(SvgLayer {
            commands: parse_svg_path(path_d),
            fill: false,
            stroke_width: stroke_width.max(0.5),
        });
        self
    }

    /// Appends another filled layer to this icon.
    pub fn with_fill_layer(mut self, path_d: &str) -> Self {
        self.layers.push(SvgLayer {
            commands: parse_svg_path(path_d),
            fill: true,
            stroke_width: 0.0,
        });
        self
    }
}

/// Extensible icon pack registry supporting overrides of built-in [`Icon`] glyphs plus custom
/// named, extension-keyed, and filename-keyed vector icons from plugins.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IconRegistry {
    pub pack_name: Option<String>,
    /// O(1) direct-indexed overrides for built-in [`Icon`] variants (lazy-allocated so an empty
    /// registry incurs zero heap allocation).
    builtins: Option<Box<[Option<SvgIcon>; Icon::COUNT]>>,
    by_name: HashMap<String, SvgIcon>,
    by_extension: HashMap<String, SvgIcon>,
    by_filename: HashMap<String, SvgIcon>,
}

impl IconRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn normalize_key(key: &str) -> String {
        let trimmed = key.trim();
        let trimmed = trimmed.strip_prefix("ui.").unwrap_or(trimmed);
        let mut out = String::with_capacity(trimmed.len());
        for b in trimmed.bytes() {
            if b != b'-' && b != b'_' {
                out.push(b.to_ascii_lowercase() as char);
            }
        }
        out
    }

    fn insert_builtin(&mut self, kind: Icon, icon: SvgIcon) {
        let table = self
            .builtins
            .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
        table[kind as usize] = Some(icon);
    }

    /// Registers a named icon (overrides any built-in [`Icon`] with matching canonical name).
    pub fn register_name(&mut self, name: impl AsRef<str>, icon: SvgIcon) {
        let norm = Self::normalize_key(name.as_ref());
        if let Some(kind) = Icon::from_name(&norm) {
            self.insert_builtin(kind, icon.clone());
        }
        self.by_name.insert(norm, icon);
    }

    /// Registers a file-extension icon (e.g. `"rs"`, `"py"`, `"iney"`).
    pub fn register_extension(&mut self, ext: impl AsRef<str>, icon: SvgIcon) {
        let key = ext
            .as_ref()
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase();
        if !key.is_empty() {
            self.by_extension.insert(key, icon);
        }
    }

    /// Registers an exact-filename icon (e.g. `"Cargo.toml"`, `"Dockerfile"`).
    pub fn register_filename(&mut self, filename: impl AsRef<str>, icon: SvgIcon) {
        let key = filename.as_ref().trim().to_ascii_lowercase();
        if !key.is_empty() {
            self.by_filename.insert(key, icon);
        }
    }

    /// Merges another icon pack on top of `self`.
    pub fn merge(&mut self, other: Self) {
        if other.pack_name.is_some() {
            self.pack_name = other.pack_name;
        }
        if let Some(other_builtins) = other.builtins {
            let table = self
                .builtins
                .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
            for (dst, src) in table.iter_mut().zip(other_builtins) {
                if src.is_some() {
                    *dst = src;
                }
            }
        }
        self.by_name.extend(other.by_name);
        self.by_extension.extend(other.by_extension);
        self.by_filename.extend(other.by_filename);
    }

    /// Looks up a plugin override for built-in [`Icon`] `kind` in O(1) without allocating.
    #[must_use]
    #[inline]
    pub fn resolve_icon(&self, kind: Icon) -> Option<&SvgIcon> {
        self.builtins
            .as_deref()
            .and_then(|table| table[kind as usize].as_ref())
    }

    /// Looks up a custom named icon (e.g. `"plugin.git"`, `"Folder"`, `"ui.settings"`).
    #[must_use]
    pub fn resolve_name(&self, name: &str) -> Option<&SvgIcon> {
        if self.by_name.is_empty() {
            return None;
        }
        let trimmed = name.trim();
        let trimmed = trimmed.strip_prefix("ui.").unwrap_or(trimmed);
        if trimmed
            .bytes()
            .all(|b| !b.is_ascii_uppercase() && b != b'-' && b != b'_')
        {
            return self.by_name.get(trimmed);
        }
        self.by_name.get(&Self::normalize_key(trimmed))
    }

    /// Looks up a file icon by exact filename first, then by file extension.
    #[must_use]
    pub fn resolve_file(&self, filename: &str) -> Option<&SvgIcon> {
        if self.by_filename.is_empty() && self.by_extension.is_empty() {
            return None;
        }
        let trimmed = filename.trim();
        if trimmed.bytes().all(|b| !b.is_ascii_uppercase()) {
            if let Some(svg) = self.by_filename.get(trimmed) {
                return Some(svg);
            }
            return trimmed
                .rsplit_once('.')
                .and_then(|(_, ext)| self.by_extension.get(ext));
        }
        let lower = trimmed.to_ascii_lowercase();
        if let Some(svg) = self.by_filename.get(&lower) {
            return Some(svg);
        }
        lower
            .rsplit_once('.')
            .and_then(|(_, ext)| self.by_extension.get(ext))
    }

    /// Total number of registered custom icons across all maps.
    #[must_use]
    pub fn len(&self) -> usize {
        self.by_name.len() + self.by_extension.len() + self.by_filename.len()
    }

    /// Returns `true` when no custom icons are loaded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl IntoReactive<Self> for Icon {
    #[inline]
    fn resolve_reactive(self) -> Self {
        self
    }
}

impl IntoReactive<Icon> for Signal<Icon> {
    #[inline]
    fn resolve_reactive(self) -> Icon {
        self.get()
    }
}

impl IntoReactive<Icon> for ReadSignal<Icon> {
    #[inline]
    fn resolve_reactive(self) -> Icon {
        self.get()
    }
}

impl IntoReactive<Icon> for Memo<Icon> {
    #[inline]
    fn resolve_reactive(self) -> Icon {
        self.get()
    }
}

/// Renders a crisp pure-vector icon tinted with the active theme's primary `text` ink.
pub fn icon(theme: Theme, kind: Icon, size: f32) -> View {
    icon_colored(kind, size, move || theme.get().text)
}

/// Renders a crisp pure-vector icon tinted with the active theme's `text_muted` ink.
pub fn icon_muted(theme: Theme, kind: Icon, size: f32) -> View {
    icon_colored(kind, size, move || theme.get().text_muted)
}

/// Renders a crisp pure-vector icon tinted with a reactive `color` closure.
pub fn icon_colored(kind: Icon, size: f32, color: impl Fn() -> Color + 'static) -> View {
    icon_reactive(size, move || kind, color)
}

/// Renders a crisp pure-vector icon whose glyph `kind` and `color` both update reactively.
///
/// Automatically honors any active plugin [`IconRegistry`] provided through [`Theme`] context,
/// repainting immediately on icon-pack hot-swaps with `0.0%` idle CPU.
pub fn icon_reactive(
    size: f32,
    kind: impl Fn() -> Icon + 'static,
    color: impl Fn() -> Color + 'static,
) -> View {
    let theme_ctx = try_use_context::<Theme>();
    let kind_rc: Rc<dyn Fn() -> Icon> = Rc::new(kind);
    let color_rc: Rc<dyn Fn() -> Color> = Rc::new(color);
    let draw_kind = Rc::clone(&kind_rc);
    let draw_col = Rc::clone(&color_rc);
    let track_kind = kind_rc;
    let track_col = color_rc;
    let sz = size.max(8.0);
    canvas(move |ctx| {
        let k = draw_kind();
        let col = draw_col();
        if let Some(t) = theme_ctx {
            let reg = t.icons_untracked();
            if let Some(svg) = reg.resolve_icon(k) {
                paint_svg_icon(ctx, svg, col);
                return;
            }
        }
        paint_icon(ctx, k, col);
    })
    .w(sz)
    .h(sz)
    .invalidate_canvas_when(move || {
        let _ = track_kind();
        let _ = track_col();
        if let Some(t) = theme_ctx {
            let _ = t.icons_signal().get();
        }
    })
}

/// Renders an icon by string key (checking the active [`IconRegistry`] first, then falling back
/// to [`Icon::from_name`] or `fallback`).
pub fn icon_by_name(
    theme: Theme,
    name: impl Into<String>,
    fallback: Icon,
    size: f32,
    color: impl Fn() -> Color + 'static,
) -> View {
    let raw_name = name.into();
    let norm_name = IconRegistry::normalize_key(&raw_name);
    let resolved_builtin = Icon::from_name(&norm_name).unwrap_or(fallback);
    let color_rc: Rc<dyn Fn() -> Color> = Rc::new(color);
    let draw_col = Rc::clone(&color_rc);
    let track_col = color_rc;
    let sz = size.max(8.0);
    canvas(move |ctx| {
        let col = draw_col();
        let reg = theme.icons_untracked();
        if let Some(svg) = reg
            .resolve_name(&norm_name)
            .or_else(|| reg.resolve_icon(resolved_builtin))
        {
            paint_svg_icon(ctx, svg, col);
            return;
        }
        paint_icon(ctx, resolved_builtin, col);
    })
    .w(sz)
    .h(sz)
    .invalidate_canvas_when(move || {
        let _ = track_col();
        let _ = theme.icons_signal().get();
    })
}

/// Renders a file icon matching `filename` against the active [`IconRegistry`] (exact filename
/// or extension), falling back to `fallback` [`Icon`].
pub fn icon_for_file(
    theme: Theme,
    filename: impl Into<String>,
    fallback: Icon,
    size: f32,
    color: impl Fn() -> Color + 'static,
) -> View {
    let fname = filename.into().trim().to_ascii_lowercase();
    let color_rc: Rc<dyn Fn() -> Color> = Rc::new(color);
    let draw_col = Rc::clone(&color_rc);
    let track_col = color_rc;
    let sz = size.max(8.0);
    canvas(move |ctx| {
        let col = draw_col();
        let reg = theme.icons_untracked();
        if let Some(svg) = reg
            .resolve_file(&fname)
            .or_else(|| reg.resolve_icon(fallback))
        {
            paint_svg_icon(ctx, svg, col);
            return;
        }
        paint_icon(ctx, fallback, col);
    })
    .w(sz)
    .h(sz)
    .invalidate_canvas_when(move || {
        let _ = track_col();
        let _ = theme.icons_signal().get();
    })
}

/// Paints a pre-parsed [`SvgIcon`] into `ctx` centered and scaled to fit `ctx.size()`.
pub fn paint_svg_icon(ctx: &mut CanvasContext<'_>, svg: &SvgIcon, color: Color) {
    let sz = ctx.size();
    let side = sz.width.min(sz.height);
    if side < 4.0 || color.a <= 0.001 {
        return;
    }
    let scale = side / svg.view_box.max(1.0);
    let ox = (sz.width - side) * 0.5;
    let oy = (sz.height - side) * 0.5;

    for layer in &svg.layers {
        let mut path = VectorPath::new();
        path.commands.reserve(layer.commands.len());
        for &cmd in &layer.commands {
            match cmd {
                SvgCmd::MoveTo(x, y) => {
                    path.move_to(ox + x * scale, oy + y * scale);
                }
                SvgCmd::LineTo(x, y) => {
                    path.line_to(ox + x * scale, oy + y * scale);
                }
                SvgCmd::QuadTo(cx, cy, x, y) => {
                    path.quad_to(
                        ox + cx * scale,
                        oy + cy * scale,
                        ox + x * scale,
                        oy + y * scale,
                    );
                }
                SvgCmd::CubicTo(c1x, c1y, c2x, c2y, x, y) => {
                    path.cubic_to(
                        ox + c1x * scale,
                        oy + c1y * scale,
                        ox + c2x * scale,
                        oy + c2y * scale,
                        ox + x * scale,
                        oy + y * scale,
                    );
                }
                SvgCmd::Close => {
                    path.close();
                }
            }
        }
        if path.commands.is_empty() {
            continue;
        }
        if layer.fill {
            ctx.fill_path(&path, color);
        } else {
            let sw = (layer.stroke_width * scale).max(1.05);
            ctx.stroke_path(&path, color, StrokeStyle::new(sw).with_cap(LineCap::Round));
        }
    }
}

/// Pure-Rust SVG `d="..."` path parser supporting `M/m/L/l/H/h/V/v/Q/q/T/t/C/c/S/s/A/a/Z/z`.
#[must_use]
pub fn parse_svg_path(d: &str) -> Vec<SvgCmd> {
    let bytes = d.as_bytes();
    let len = bytes.len();
    let mut i = 0_usize;
    let mut out = Vec::new();
    let mut cur = (0.0_f32, 0.0_f32);
    let mut start = (0.0_f32, 0.0_f32);
    let mut last_ctrl: Option<(f32, f32)> = None;
    let mut last_cmd = b'\0';
    let mut cmd = b'\0';

    let skip_sep = |pos: &mut usize| {
        while *pos < len && (bytes[*pos].is_ascii_whitespace() || bytes[*pos] == b',') {
            *pos += 1;
        }
    };
    let next_num = |pos: &mut usize| -> Option<f32> {
        skip_sep(pos);
        if *pos >= len {
            return None;
        }
        let start_idx = *pos;
        if matches!(bytes[*pos], b'+' | b'-') {
            *pos += 1;
        }
        let mut saw_digit = false;
        let mut saw_dot = false;
        while *pos < len {
            let b = bytes[*pos];
            if b.is_ascii_digit() {
                saw_digit = true;
                *pos += 1;
            } else if b == b'.' && !saw_dot {
                saw_dot = true;
                *pos += 1;
            } else {
                break;
            }
        }
        if !saw_digit {
            *pos = start_idx;
            return None;
        }
        if *pos < len && matches!(bytes[*pos], b'e' | b'E') {
            let exp_start = *pos;
            *pos += 1;
            if *pos < len && matches!(bytes[*pos], b'+' | b'-') {
                *pos += 1;
            }
            let mut exp_digits = false;
            while *pos < len && bytes[*pos].is_ascii_digit() {
                exp_digits = true;
                *pos += 1;
            }
            if !exp_digits {
                *pos = exp_start;
            }
        }
        d[start_idx..*pos].parse::<f32>().ok()
    };

    while i < len {
        skip_sep(&mut i);
        if i >= len {
            break;
        }
        if bytes[i].is_ascii_alphabetic() {
            cmd = bytes[i];
            i += 1;
        } else if cmd == b'\0' {
            break;
        }

        match cmd {
            b'M' | b'm' => {
                let Some(x) = next_num(&mut i) else { break };
                let Some(y) = next_num(&mut i) else { break };
                let (nx, ny) = if cmd == b'm' {
                    (cur.0 + x, cur.1 + y)
                } else {
                    (x, y)
                };
                out.push(SvgCmd::MoveTo(nx, ny));
                cur = (nx, ny);
                start = cur;
                last_ctrl = None;
                last_cmd = cmd;
                // Subsequent coordinate pairs after M/m are treated as implicit L/l.
                cmd = if cmd == b'm' { b'l' } else { b'L' };
            }
            b'L' | b'l' => {
                let Some(x) = next_num(&mut i) else { break };
                let Some(y) = next_num(&mut i) else { break };
                let (nx, ny) = if cmd == b'l' {
                    (cur.0 + x, cur.1 + y)
                } else {
                    (x, y)
                };
                out.push(SvgCmd::LineTo(nx, ny));
                cur = (nx, ny);
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'H' | b'h' => {
                let Some(x) = next_num(&mut i) else { break };
                let nx = if cmd == b'h' { cur.0 + x } else { x };
                out.push(SvgCmd::LineTo(nx, cur.1));
                cur.0 = nx;
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'V' | b'v' => {
                let Some(y) = next_num(&mut i) else { break };
                let ny = if cmd == b'v' { cur.1 + y } else { y };
                out.push(SvgCmd::LineTo(cur.0, ny));
                cur.1 = ny;
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'Q' | b'q' => {
                let (Some(cx), Some(cy), Some(x), Some(y)) = (
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                ) else {
                    break;
                };
                let (ncx, ncy, nx, ny) = if cmd == b'q' {
                    (cur.0 + cx, cur.1 + cy, cur.0 + x, cur.1 + y)
                } else {
                    (cx, cy, x, y)
                };
                out.push(SvgCmd::QuadTo(ncx, ncy, nx, ny));
                last_ctrl = Some((ncx, ncy));
                cur = (nx, ny);
                last_cmd = cmd;
            }
            b'T' | b't' => {
                let (Some(x), Some(y)) = (next_num(&mut i), next_num(&mut i)) else {
                    break;
                };
                let (ncx, ncy) = if matches!(last_cmd, b'Q' | b'q' | b'T' | b't')
                    && let Some((px, py)) = last_ctrl
                {
                    (2.0 * cur.0 - px, 2.0 * cur.1 - py)
                } else {
                    cur
                };
                let (nx, ny) = if cmd == b't' {
                    (cur.0 + x, cur.1 + y)
                } else {
                    (x, y)
                };
                out.push(SvgCmd::QuadTo(ncx, ncy, nx, ny));
                last_ctrl = Some((ncx, ncy));
                cur = (nx, ny);
                last_cmd = cmd;
            }
            b'C' | b'c' => {
                let (Some(c1x), Some(c1y), Some(c2x), Some(c2y), Some(x), Some(y)) = (
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                ) else {
                    break;
                };
                let (a1x, a1y, a2x, a2y, nx, ny) = if cmd == b'c' {
                    (
                        cur.0 + c1x,
                        cur.1 + c1y,
                        cur.0 + c2x,
                        cur.1 + c2y,
                        cur.0 + x,
                        cur.1 + y,
                    )
                } else {
                    (c1x, c1y, c2x, c2y, x, y)
                };
                out.push(SvgCmd::CubicTo(a1x, a1y, a2x, a2y, nx, ny));
                last_ctrl = Some((a2x, a2y));
                cur = (nx, ny);
                last_cmd = cmd;
            }
            b'S' | b's' => {
                let (Some(c2x), Some(c2y), Some(x), Some(y)) = (
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                ) else {
                    break;
                };
                let (a1x, a1y) = if matches!(last_cmd, b'C' | b'c' | b'S' | b's')
                    && let Some((px, py)) = last_ctrl
                {
                    (2.0 * cur.0 - px, 2.0 * cur.1 - py)
                } else {
                    cur
                };
                let (a2x, a2y, nx, ny) = if cmd == b's' {
                    (cur.0 + c2x, cur.1 + c2y, cur.0 + x, cur.1 + y)
                } else {
                    (c2x, c2y, x, y)
                };
                out.push(SvgCmd::CubicTo(a1x, a1y, a2x, a2y, nx, ny));
                last_ctrl = Some((a2x, a2y));
                cur = (nx, ny);
                last_cmd = cmd;
            }
            b'A' | b'a' => {
                // Parse full 7-parameter elliptical arc and approximate smoothly with cubic segments.
                let (
                    Some(rx),
                    Some(ry),
                    Some(x_rot),
                    Some(large_arc),
                    Some(sweep),
                    Some(x),
                    Some(y),
                ) = (
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                    next_num(&mut i),
                )
                else {
                    break;
                };
                let (nx, ny) = if cmd == b'a' {
                    (cur.0 + x, cur.1 + y)
                } else {
                    (x, y)
                };
                append_svg_arc(
                    &mut out,
                    cur,
                    (nx, ny),
                    rx.abs(),
                    ry.abs(),
                    x_rot,
                    large_arc.abs() > 0.5,
                    sweep.abs() > 0.5,
                );
                cur = (nx, ny);
                last_ctrl = None;
                last_cmd = cmd;
            }
            b'Z' | b'z' => {
                out.push(SvgCmd::Close);
                cur = start;
                last_ctrl = None;
                last_cmd = cmd;
                cmd = b'\0';
            }
            _ => break,
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn append_svg_arc(
    out: &mut Vec<SvgCmd>,
    p0: (f32, f32),
    p1: (f32, f32),
    mut rx: f32,
    mut ry: f32,
    x_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
) {
    if (p0.0 - p1.0).abs() < 1e-4 && (p0.1 - p1.1).abs() < 1e-4 {
        return;
    }
    if rx < 1e-4 || ry < 1e-4 {
        out.push(SvgCmd::LineTo(p1.0, p1.1));
        return;
    }
    let phi = x_rot_deg.to_radians();
    let (sin_p, cos_p) = phi.sin_cos();
    let dx2 = (p0.0 - p1.0) * 0.5;
    let dy2 = (p0.1 - p1.1) * 0.5;
    let x1p = cos_p * dx2 + sin_p * dy2;
    let y1p = -sin_p * dx2 + cos_p * dy2;

    let lam = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lam > 1.0 {
        let s = lam.sqrt();
        rx *= s;
        ry *= s;
    }
    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let num = (rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p).max(0.0);
    let den = (rx2 * y1p * y1p + ry2 * x1p * x1p).max(1e-6);
    let coef = (num / den).sqrt() * if large_arc == sweep { -1.0 } else { 1.0 };
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * (-ry * x1p / rx);
    let cx = cos_p * cxp - sin_p * cyp + f32::midpoint(p0.0, p1.0);
    let cy = sin_p * cxp + cos_p * cyp + f32::midpoint(p0.1, p1.1);

    let vec_angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
        let dot = ux * vx + uy * vy;
        let det = ux * vy - uy * vx;
        det.atan2(dot)
    };
    let theta1 = vec_angle(1.0, 0.0, (x1p - cxp) / rx, (y1p - cyp) / ry);
    let mut dtheta = vec_angle(
        (x1p - cxp) / rx,
        (y1p - cyp) / ry,
        (-x1p - cxp) / rx,
        (-y1p - cyp) / ry,
    );
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f32::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f32::consts::TAU;
    }
    let segs = ((dtheta.abs() / std::f32::consts::FRAC_PI_2).ceil() as usize).max(1);
    let step = dtheta / segs as f32;
    let alpha = (4.0 / 3.0) * (step * 0.25).tan();
    let map = |tx: f32, ty: f32| -> (f32, f32) {
        (
            cx + cos_p * (rx * tx) - sin_p * (ry * ty),
            cy + sin_p * (rx * tx) + cos_p * (ry * ty),
        )
    };
    for s in 0..segs {
        let a0 = theta1 + step * s as f32;
        let a1 = a0 + step;
        let (s0, c0) = a0.sin_cos();
        let (s1, c1) = a1.sin_cos();
        let cp1 = map(c0 - alpha * s0, s0 + alpha * c0);
        let cp2 = map(c1 + alpha * s1, s1 - alpha * c1);
        let end = if s + 1 == segs { p1 } else { map(c1, s1) };
        out.push(SvgCmd::CubicTo(cp1.0, cp1.1, cp2.0, cp2.1, end.0, end.1));
    }
}

#[allow(clippy::too_many_lines)]
fn paint_icon(ctx: &mut CanvasContext<'_>, kind: Icon, color: Color) {
    let sz = ctx.size();
    let side = sz.width.min(sz.height);
    if side < 4.0 || color.a <= 0.001 {
        return;
    }
    let s = side / 16.0;
    let ox = (sz.width - side) * 0.5;
    let oy = (sz.height - side) * 0.5;
    let pt = |x: f32, y: f32| Point::new(ox + x * s, oy + y * s);
    let rect = |x: f32, y: f32, w: f32, h: f32| Rect::new(ox + x * s, oy + y * s, w * s, h * s);
    let stroke = StrokeStyle::new((1.45 * s).max(1.2)).with_cap(LineCap::Round);
    let thin = StrokeStyle::new((1.25 * s).max(1.05)).with_cap(LineCap::Round);

    let mut path = VectorPath::new();
    match kind {
        Icon::Files => {
            path.add_rounded_rect(rect(2.8, 4.6, 7.6, 9.2), 1.3 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut back = VectorPath::new();
            back.move_to(pt(5.6, 4.4).x, pt(5.6, 4.4).y)
                .line_to(pt(5.6, 3.0).x, pt(5.6, 3.0).y)
                .line_to(pt(12.8, 3.0).x, pt(12.8, 3.0).y)
                .line_to(pt(12.8, 11.4).x, pt(12.8, 11.4).y)
                .line_to(pt(10.6, 11.4).x, pt(10.6, 11.4).y);
            ctx.stroke_path(&back, color, stroke);
        }
        Icon::Search => {
            path.add_circle(pt(7.1, 7.1).x, pt(7.1, 7.1).y, 4.3 * s);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(10.3, 10.3), pt(13.6, 13.6), stroke.width, color);
        }
        Icon::Symbols | Icon::FileBraces => {
            path.move_to(pt(6.0, 2.8).x, pt(6.0, 2.8).y)
                .quad_to(
                    pt(4.3, 2.8).x,
                    pt(4.3, 2.8).y,
                    pt(4.3, 4.6).x,
                    pt(4.6, 4.6).y,
                )
                .line_to(pt(4.3, 6.4).x, pt(4.3, 6.4).y)
                .quad_to(
                    pt(4.3, 8.0).x,
                    pt(4.3, 8.0).y,
                    pt(2.7, 8.0).x,
                    pt(2.7, 8.0).y,
                )
                .quad_to(
                    pt(4.3, 8.0).x,
                    pt(4.3, 8.0).y,
                    pt(4.3, 9.6).x,
                    pt(4.3, 9.6).y,
                )
                .line_to(pt(4.3, 11.4).x, pt(4.3, 11.4).y)
                .quad_to(
                    pt(4.3, 13.2).x,
                    pt(4.3, 13.2).y,
                    pt(6.0, 13.2).x,
                    pt(6.0, 13.2).y,
                );
            ctx.stroke_path(&path, color, stroke);
            let mut right = VectorPath::new();
            right
                .move_to(pt(10.0, 2.8).x, pt(10.0, 2.8).y)
                .quad_to(
                    pt(11.7, 2.8).x,
                    pt(11.7, 2.8).y,
                    pt(11.7, 4.6).x,
                    pt(11.7, 4.6).y,
                )
                .line_to(pt(11.7, 6.4).x, pt(11.7, 6.4).y)
                .quad_to(
                    pt(11.7, 8.0).x,
                    pt(11.7, 8.0).y,
                    pt(13.3, 8.0).x,
                    pt(13.3, 8.0).y,
                )
                .quad_to(
                    pt(11.7, 8.0).x,
                    pt(11.7, 8.0).y,
                    pt(11.7, 9.6).x,
                    pt(11.7, 9.6).y,
                )
                .line_to(pt(11.7, 11.4).x, pt(11.7, 11.4).y)
                .quad_to(
                    pt(11.7, 13.2).x,
                    pt(11.7, 13.2).y,
                    pt(10.0, 13.2).x,
                    pt(10.0, 13.2).y,
                );
            ctx.stroke_path(&right, color, stroke);
        }
        Icon::SidebarLeft => {
            path.add_rounded_rect(rect(2.2, 2.8, 11.6, 10.4), 1.8 * s);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(6.2, 2.9), pt(6.2, 13.1), stroke.width, color);
        }
        Icon::PanelBottom => {
            path.add_rounded_rect(rect(2.2, 2.8, 11.6, 10.4), 1.8 * s);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(2.3, 9.5), pt(13.7, 9.5), stroke.width, color);
        }
        Icon::Minimap => {
            path.add_rounded_rect(rect(2.2, 2.8, 11.6, 10.4), 1.8 * s);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(9.8, 2.9), pt(9.8, 13.1), thin.width, color);
            ctx.draw_line(pt(11.2, 5.6), pt(12.4, 5.6), thin.width, color);
            ctx.draw_line(pt(11.2, 8.0), pt(12.4, 8.0), thin.width, color);
            ctx.draw_line(pt(11.2, 10.4), pt(12.2, 10.4), thin.width, color);
        }
        Icon::Minimize => {
            ctx.draw_line(pt(3.5, 8.0), pt(12.5, 8.0), stroke.width, color);
        }
        Icon::Maximize => {
            path.add_rounded_rect(rect(3.5, 3.5, 9.0, 9.0), 1.3 * s);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::Close => {
            ctx.draw_line(pt(4.1, 4.1), pt(11.9, 11.9), stroke.width, color);
            ctx.draw_line(pt(11.9, 4.1), pt(4.1, 11.9), stroke.width, color);
        }
        Icon::PopOut => {
            path.add_polyline(&[
                pt(7.8, 3.5),
                pt(3.4, 3.5),
                pt(3.4, 12.6),
                pt(12.5, 12.6),
                pt(12.5, 8.2),
            ]);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(7.6, 8.4), pt(12.8, 3.2), stroke.width, color);
            let mut head = VectorPath::new();
            head.add_polyline(&[pt(9.2, 3.2), pt(12.8, 3.2), pt(12.8, 6.8)]);
            ctx.stroke_path(&head, color, stroke);
        }
        Icon::ChevronRight => {
            path.add_polyline(&[pt(6.0, 4.0), pt(10.0, 8.0), pt(6.0, 12.0)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::ChevronDown => {
            path.add_polyline(&[pt(4.0, 6.0), pt(8.0, 10.0), pt(12.0, 6.0)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::ChevronLeft => {
            path.add_polyline(&[pt(10.0, 4.0), pt(6.0, 8.0), pt(10.0, 12.0)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::ArrowLeft => {
            ctx.draw_line(pt(12.6, 8.0), pt(3.6, 8.0), stroke.width, color);
            path.add_polyline(&[pt(7.0, 4.4), pt(3.4, 8.0), pt(7.0, 11.6)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::ArrowRight => {
            ctx.draw_line(pt(3.4, 8.0), pt(12.4, 8.0), stroke.width, color);
            path.add_polyline(&[pt(9.0, 4.4), pt(12.6, 8.0), pt(9.0, 11.6)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::ArrowUp => {
            ctx.draw_line(pt(8.0, 12.6), pt(8.0, 3.6), stroke.width, color);
            path.add_polyline(&[pt(4.4, 7.0), pt(8.0, 3.4), pt(11.6, 7.0)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::ArrowDown => {
            ctx.draw_line(pt(8.0, 3.4), pt(8.0, 12.4), stroke.width, color);
            path.add_polyline(&[pt(4.4, 9.0), pt(8.0, 12.6), pt(11.6, 9.0)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::Refresh => {
            // 290° clockwise arc + arrowhead on top-right.
            let steps = 18;
            let start_ang = -0.35_f32;
            let sweep = 4.95_f32;
            for i in 0..=steps {
                let ang = start_ang + sweep * (i as f32 / steps as f32);
                let (sn, cs) = ang.sin_cos();
                let p = pt(8.0 + cs * 4.8, 8.0 + sn * 4.8);
                if i == 0 {
                    path.move_to(p.x, p.y);
                } else {
                    path.line_to(p.x, p.y);
                }
            }
            ctx.stroke_path(&path, color, stroke);
            let mut head = VectorPath::new();
            head.add_polyline(&[pt(10.6, 2.8), pt(12.8, 5.4), pt(9.8, 6.2)]);
            ctx.stroke_path(&head, color, stroke);
        }
        Icon::Eye => {
            path.move_to(pt(2.0, 8.0).x, pt(2.0, 8.0).y)
                .quad_to(
                    pt(8.0, 2.6).x,
                    pt(8.0, 2.6).y,
                    pt(14.0, 8.0).x,
                    pt(14.0, 8.0).y,
                )
                .quad_to(
                    pt(8.0, 13.4).x,
                    pt(8.0, 13.4).y,
                    pt(2.0, 8.0).x,
                    pt(2.0, 8.0).y,
                )
                .close();
            ctx.stroke_path(&path, color, stroke);
            let mut pupil = VectorPath::new();
            pupil.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 1.9 * s);
            ctx.fill_path(&pupil, color);
        }
        Icon::EyeOff => {
            path.move_to(pt(2.2, 8.0).x, pt(2.2, 8.0).y)
                .quad_to(
                    pt(8.0, 3.0).x,
                    pt(8.0, 3.0).y,
                    pt(13.8, 8.0).x,
                    pt(13.8, 8.0).y,
                )
                .quad_to(
                    pt(8.0, 13.0).x,
                    pt(8.0, 13.0).y,
                    pt(2.2, 8.0).x,
                    pt(2.2, 8.0).y,
                )
                .close();
            ctx.stroke_path(&path, color, thin);
            let mut pupil = VectorPath::new();
            pupil.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 1.5 * s);
            ctx.stroke_path(&pupil, color, thin);
            ctx.draw_line(pt(2.8, 2.8), pt(13.2, 13.2), stroke.width, color);
        }
        Icon::Replace => {
            ctx.draw_line(pt(3.2, 5.5), pt(12.6, 5.5), stroke.width, color);
            path.add_polyline(&[pt(9.8, 3.0), pt(12.8, 5.5), pt(9.8, 8.0)]);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(12.8, 10.5), pt(3.4, 10.5), stroke.width, color);
            let mut b = VectorPath::new();
            b.add_polyline(&[pt(6.2, 8.0), pt(3.2, 10.5), pt(6.2, 13.0)]);
            ctx.stroke_path(&b, color, stroke);
        }
        Icon::Sun => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 2.7 * s);
            ctx.stroke_path(&path, color, stroke);
            let dirs: [(f32, f32); 8] = [
                (0.0, -1.0),
                (0.707, -0.707),
                (1.0, 0.0),
                (0.707, 0.707),
                (0.0, 1.0),
                (-0.707, 0.707),
                (-1.0, 0.0),
                (-0.707, -0.707),
            ];
            for (dx, dy) in dirs {
                ctx.draw_line(
                    pt(8.0 + dx * 4.7, 8.0 + dy * 4.7),
                    pt(8.0 + dx * 6.2, 8.0 + dy * 6.2),
                    thin.width,
                    color,
                );
            }
        }
        Icon::Moon => {
            path.move_to(pt(12.8, 9.8).x, pt(12.8, 9.8).y)
                .cubic_to(
                    pt(11.8, 12.2).x,
                    pt(11.8, 12.2).y,
                    pt(9.0, 13.6).x,
                    pt(9.0, 13.6).y,
                    pt(6.2, 12.5).x,
                    pt(6.2, 12.5).y,
                )
                .cubic_to(
                    pt(3.2, 11.3).x,
                    pt(3.2, 11.3).y,
                    pt(2.4, 7.6).x,
                    pt(2.4, 7.6).y,
                    pt(4.0, 4.9).x,
                    pt(4.0, 4.9).y,
                )
                .cubic_to(
                    pt(5.0, 3.4).x,
                    pt(5.0, 3.4).y,
                    pt(6.7, 2.6).x,
                    pt(6.7, 2.6).y,
                    pt(8.2, 2.7).x,
                    pt(8.2, 2.7).y,
                )
                .cubic_to(
                    pt(6.6, 4.4).x,
                    pt(6.6, 4.4).y,
                    pt(6.6, 7.2).x,
                    pt(6.6, 7.2).y,
                    pt(8.3, 8.9).x,
                    pt(8.3, 8.9).y,
                )
                .cubic_to(
                    pt(9.6, 10.2).x,
                    pt(9.6, 10.2).y,
                    pt(11.3, 10.4).x,
                    pt(11.3, 10.4).y,
                    pt(12.8, 9.8).x,
                    pt(12.8, 9.8).y,
                )
                .close();
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::Contrast => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 5.2 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut half = VectorPath::new();
            let r = 4.6 * s;
            let cx = pt(8.0, 8.0).x;
            let cy = pt(8.0, 8.0).y;
            let k = r * 0.552_284_8;
            half.move_to(cx, cy - r)
                .cubic_to(cx + k, cy - r, cx + r, cy - k, cx + r, cy)
                .cubic_to(cx + r, cy + k, cx + k, cy + r, cx, cy + r)
                .close();
            ctx.fill_path(&half, color);
        }
        Icon::Globe => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 5.4 * s);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(2.7, 8.0), pt(13.3, 8.0), thin.width, color);
            let mut mer = VectorPath::new();
            mer.move_to(pt(8.0, 2.7).x, pt(8.0, 2.7).y)
                .cubic_to(
                    pt(10.6, 4.6).x,
                    pt(10.6, 4.6).y,
                    pt(10.6, 11.4).x,
                    pt(10.6, 11.4).y,
                    pt(8.0, 13.3).x,
                    pt(8.0, 13.3).y,
                )
                .cubic_to(
                    pt(5.4, 11.4).x,
                    pt(5.4, 11.4).y,
                    pt(5.4, 4.6).x,
                    pt(5.4, 4.6).y,
                    pt(8.0, 2.7).x,
                    pt(8.0, 2.7).y,
                );
            ctx.stroke_path(&mer, color, thin);
        }
        Icon::Plus => {
            ctx.draw_line(pt(8.0, 3.4), pt(8.0, 12.6), stroke.width, color);
            ctx.draw_line(pt(3.4, 8.0), pt(12.6, 8.0), stroke.width, color);
        }
        Icon::Minus => {
            ctx.draw_line(pt(3.4, 8.0), pt(12.6, 8.0), stroke.width, color);
        }
        Icon::Save => {
            ctx.draw_line(pt(8.0, 2.8), pt(8.0, 9.6), stroke.width, color);
            path.add_polyline(&[pt(5.2, 6.8), pt(8.0, 9.6), pt(10.8, 6.8)]);
            ctx.stroke_path(&path, color, stroke);
            let mut tray = VectorPath::new();
            tray.add_polyline(&[pt(3.0, 10.6), pt(3.0, 12.8), pt(13.0, 12.8), pt(13.0, 10.6)]);
            ctx.stroke_path(&tray, color, stroke);
        }
        Icon::Check => {
            path.add_polyline(&[pt(3.2, 8.4), pt(6.5, 11.7), pt(12.8, 4.6)]);
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::Folder => {
            path.move_to(pt(2.2, 4.0).x, pt(2.2, 4.0).y)
                .line_to(pt(6.2, 4.0).x, pt(6.2, 4.0).y)
                .line_to(pt(7.7, 5.5).x, pt(7.7, 5.5).y)
                .line_to(pt(13.8, 5.5).x, pt(13.8, 5.5).y)
                .line_to(pt(13.8, 12.6).x, pt(13.8, 12.6).y)
                .line_to(pt(2.2, 12.6).x, pt(2.2, 12.6).y)
                .close();
            ctx.stroke_path(&path, color, stroke);
        }
        Icon::FolderOpen => {
            path.move_to(pt(2.2, 12.4).x, pt(2.2, 12.4).y)
                .line_to(pt(2.2, 4.0).x, pt(2.2, 4.0).y)
                .line_to(pt(6.2, 4.0).x, pt(6.2, 4.0).y)
                .line_to(pt(7.6, 5.4).x, pt(7.6, 5.4).y)
                .line_to(pt(13.2, 5.4).x, pt(13.2, 5.4).y)
                .line_to(pt(13.2, 7.4).x, pt(13.2, 7.4).y);
            ctx.stroke_path(&path, color, stroke);
            let mut flap = VectorPath::new();
            flap.move_to(pt(2.2, 12.6).x, pt(2.2, 12.6).y)
                .line_to(pt(3.8, 7.6).x, pt(3.8, 7.6).y)
                .line_to(pt(14.2, 7.6).x, pt(14.2, 7.6).y)
                .line_to(pt(12.8, 12.6).x, pt(12.8, 12.6).y)
                .close();
            ctx.stroke_path(&flap, color, stroke);
        }
        Icon::FileCode => {
            path.move_to(pt(3.6, 2.2).x, pt(3.6, 2.2).y)
                .line_to(pt(9.6, 2.2).x, pt(9.6, 2.2).y)
                .line_to(pt(12.4, 5.0).x, pt(12.4, 5.0).y)
                .line_to(pt(12.4, 13.8).x, pt(12.4, 13.8).y)
                .line_to(pt(3.6, 13.8).x, pt(3.6, 13.8).y)
                .close();
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(5.8, 8.6), pt(10.2, 8.6), thin.width, color);
            ctx.draw_line(pt(5.8, 11.0), pt(8.8, 11.0), thin.width, color);
        }
        Icon::FileRust => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 3.8 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut core = VectorPath::new();
            core.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 1.4 * s);
            ctx.fill_path(&core, color);
            for i in 0..6 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_3;
                let (sn, cs) = ang.sin_cos();
                ctx.draw_line(
                    pt(8.0 + cs * 4.4, 8.0 + sn * 4.4),
                    pt(8.0 + cs * 5.9, 8.0 + sn * 5.9),
                    stroke.width,
                    color,
                );
            }
        }
        Icon::FileDiamond => {
            path.move_to(pt(8.0, 2.4).x, pt(8.0, 2.4).y)
                .line_to(pt(13.6, 8.0).x, pt(13.6, 8.0).y)
                .line_to(pt(8.0, 13.6).x, pt(8.0, 13.6).y)
                .line_to(pt(2.4, 8.0).x, pt(2.4, 8.0).y)
                .close();
            ctx.stroke_path(&path, color, stroke);
            let mut inner = VectorPath::new();
            inner
                .move_to(pt(8.0, 5.7).x, pt(8.0, 5.7).y)
                .line_to(pt(10.3, 8.0).x, pt(10.3, 8.0).y)
                .line_to(pt(8.0, 10.3).x, pt(8.0, 10.3).y)
                .line_to(pt(5.7, 8.0).x, pt(5.7, 8.0).y)
                .close();
            ctx.fill_path(&inner, color);
        }
        Icon::FileSliders => {
            ctx.draw_line(pt(2.8, 4.6), pt(13.2, 4.6), thin.width, color);
            ctx.draw_line(pt(2.8, 8.0), pt(13.2, 8.0), thin.width, color);
            ctx.draw_line(pt(2.8, 11.4), pt(13.2, 11.4), thin.width, color);
            for (cx, cy) in [(6.0, 4.6), (10.2, 8.0), (5.4, 11.4)] {
                let mut knob = VectorPath::new();
                knob.add_circle(pt(cx, cy).x, pt(cx, cy).y, 1.55 * s);
                ctx.fill_path(&knob, color);
            }
        }
        Icon::HardDrive => {
            path.add_rounded_rect(rect(2.4, 8.8, 11.2, 4.4), 1.3 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut top = VectorPath::new();
            top.add_polyline(&[pt(2.6, 9.2), pt(4.4, 4.2), pt(11.6, 4.2), pt(13.4, 9.2)]);
            ctx.stroke_path(&top, color, stroke);
            let mut led = VectorPath::new();
            led.add_circle(pt(10.9, 11.0).x, pt(10.9, 11.0).y, 0.85 * s);
            ctx.fill_path(&led, color);
        }
        Icon::ErrorCircle => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 5.5 * s);
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(5.8, 5.8), pt(10.2, 10.2), stroke.width, color);
            ctx.draw_line(pt(10.2, 5.8), pt(5.8, 10.2), stroke.width, color);
        }
        Icon::WarningTriangle => {
            path.move_to(pt(8.0, 2.5).x, pt(8.0, 2.5).y)
                .line_to(pt(13.7, 12.8).x, pt(13.7, 12.8).y)
                .line_to(pt(2.3, 12.8).x, pt(2.3, 12.8).y)
                .close();
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(8.0, 6.2), pt(8.0, 9.0), stroke.width, color);
            let mut dot = VectorPath::new();
            dot.add_circle(pt(8.0, 10.9).x, pt(8.0, 10.9).y, 0.85 * s);
            ctx.fill_path(&dot, color);
        }
        Icon::FolderPlus => {
            path.move_to(pt(2.4, 4.4).x, pt(2.4, 4.4).y)
                .line_to(pt(6.2, 4.4).x, pt(6.2, 4.4).y)
                .line_to(pt(7.6, 6.0).x, pt(7.6, 6.0).y)
                .line_to(pt(13.6, 6.0).x, pt(13.6, 6.0).y)
                .line_to(pt(13.6, 12.6).x, pt(13.6, 12.6).y)
                .line_to(pt(2.4, 12.6).x, pt(2.4, 12.6).y)
                .close();
            ctx.stroke_path(&path, color, stroke);
            ctx.draw_line(pt(8.0, 7.6), pt(8.0, 11.0), thin.width, color);
            ctx.draw_line(pt(6.3, 9.3), pt(9.7, 9.3), thin.width, color);
        }
        Icon::Home => {
            path.add_polyline(&[pt(2.5, 7.6), pt(8.0, 2.8), pt(13.5, 7.6)]);
            ctx.stroke_path(&path, color, stroke);
            let mut body = VectorPath::new();
            body.add_polyline(&[pt(4.2, 6.8), pt(4.2, 13.0), pt(11.8, 13.0), pt(11.8, 6.8)]);
            ctx.stroke_path(&body, color, stroke);
        }
        Icon::Download => {
            ctx.draw_line(pt(8.0, 2.8), pt(8.0, 10.2), stroke.width, color);
            path.add_polyline(&[pt(5.0, 7.4), pt(8.0, 10.4), pt(11.0, 7.4)]);
            ctx.stroke_path(&path, color, stroke);
            let mut tray = VectorPath::new();
            tray.add_polyline(&[pt(3.0, 10.8), pt(3.0, 13.0), pt(13.0, 13.0), pt(13.0, 10.8)]);
            ctx.stroke_path(&tray, color, stroke);
        }
        Icon::Image => {
            path.add_rounded_rect(rect(2.4, 3.0, 11.2, 10.0), 1.6 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut sun = VectorPath::new();
            sun.add_circle(pt(5.6, 6.2).x, pt(5.6, 6.2).y, 1.1 * s);
            ctx.fill_path(&sun, color);
            let mut hills = VectorPath::new();
            hills.add_polyline(&[
                pt(3.0, 11.6),
                pt(6.6, 8.2),
                pt(9.2, 10.4),
                pt(11.0, 8.8),
                pt(13.0, 11.4),
            ]);
            ctx.stroke_path(&hills, color, thin);
        }
        Icon::File => {
            path.move_to(pt(3.6, 2.4).x, pt(3.6, 2.4).y)
                .line_to(pt(9.6, 2.4).x, pt(9.6, 2.4).y)
                .line_to(pt(12.4, 5.2).x, pt(12.4, 5.2).y)
                .line_to(pt(12.4, 13.6).x, pt(12.4, 13.6).y)
                .line_to(pt(3.6, 13.6).x, pt(3.6, 13.6).y)
                .close();
            ctx.stroke_path(&path, color, stroke);
            let mut fold = VectorPath::new();
            fold.add_polyline(&[pt(9.4, 2.6), pt(9.4, 5.4), pt(12.2, 5.4)]);
            ctx.stroke_path(&fold, color, thin);
        }
        Icon::InfoCircle => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 5.5 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut dot = VectorPath::new();
            dot.add_circle(pt(8.0, 5.3).x, pt(8.0, 5.3).y, 0.85 * s);
            ctx.fill_path(&dot, color);
            ctx.draw_line(pt(8.0, 7.5), pt(8.0, 10.9), stroke.width, color);
        }
        Icon::Terminal => {
            path.add_rounded_rect(rect(2.0, 2.8, 12.0, 10.4), 2.0 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut prompt = VectorPath::new();
            prompt.add_polyline(&[pt(4.8, 6.2), pt(7.2, 8.1), pt(4.8, 10.0)]);
            ctx.stroke_path(&prompt, color, thin);
            ctx.draw_line(pt(8.4, 10.1), pt(11.3, 10.1), thin.width, color);
        }
        Icon::Settings => {
            path.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 2.4 * s);
            ctx.stroke_path(&path, color, stroke);
            let mut ring = VectorPath::new();
            ring.add_circle(pt(8.0, 8.0).x, pt(8.0, 8.0).y, 4.9 * s);
            ctx.stroke_path(&ring, color, thin);
            for i in 0..8 {
                let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                let (sin_a, cos_a) = angle.sin_cos();
                ctx.draw_line(
                    pt(8.0 + cos_a * 4.9, 8.0 + sin_a * 4.9),
                    pt(8.0 + cos_a * 6.4, 8.0 + sin_a * 6.4),
                    stroke.width,
                    color,
                );
            }
        }
        Icon::Pin => {
            path.move_to(pt(6.0, 2.8).x, pt(6.0, 2.8).y)
                .line_to(pt(10.0, 2.8).x, pt(10.0, 2.8).y)
                .line_to(pt(9.6, 6.6).x, pt(9.6, 6.6).y)
                .line_to(pt(12.2, 9.2).x, pt(12.2, 9.2).y)
                .line_to(pt(3.8, 9.2).x, pt(3.8, 9.2).y)
                .line_to(pt(6.4, 6.6).x, pt(6.4, 6.6).y)
                .close();
            ctx.stroke_path(&path, color, thin);
            ctx.draw_line(pt(8.0, 9.2), pt(8.0, 13.8), stroke.width, color);
        }
        Icon::PinOff => {
            path.move_to(pt(6.0, 2.8).x, pt(6.0, 2.8).y)
                .line_to(pt(10.0, 2.8).x, pt(10.0, 2.8).y)
                .line_to(pt(9.6, 6.6).x, pt(9.6, 6.6).y)
                .line_to(pt(12.2, 9.2).x, pt(12.2, 9.2).y)
                .line_to(pt(3.8, 9.2).x, pt(3.8, 9.2).y)
                .line_to(pt(6.4, 6.6).x, pt(6.4, 6.6).y)
                .close();
            ctx.stroke_path(&path, color, thin);
            ctx.draw_line(pt(8.0, 9.2), pt(8.0, 13.6), thin.width, color);
            ctx.draw_line(pt(2.6, 2.6), pt(13.4, 13.4), stroke.width, color);
        }
        Icon::Copy => {
            path.add_rounded_rect(rect(5.4, 5.0, 7.6, 8.6), 1.4 * s);
            ctx.stroke_path(&path, color, thin);
            let mut back = VectorPath::new();
            back.add_polyline(&[
                pt(5.4, 11.0),
                pt(3.2, 11.0),
                pt(3.2, 2.6),
                pt(10.2, 2.6),
                pt(10.2, 5.0),
            ]);
            ctx.stroke_path(&back, color, thin);
        }
        Icon::Cut => {
            let mut c1 = VectorPath::new();
            c1.add_circle(pt(4.8, 4.8).x, pt(4.8, 4.8).y, 1.9 * s);
            ctx.stroke_path(&c1, color, thin);
            let mut c2 = VectorPath::new();
            c2.add_circle(pt(4.8, 11.2).x, pt(4.8, 11.2).y, 1.9 * s);
            ctx.stroke_path(&c2, color, thin);
            ctx.draw_line(pt(6.4, 6.0), pt(13.2, 11.8), stroke.width, color);
            ctx.draw_line(pt(6.4, 10.0), pt(13.2, 4.2), stroke.width, color);
        }
        Icon::Paste => {
            path.add_rounded_rect(rect(3.2, 3.6, 9.6, 10.4), 1.5 * s);
            ctx.stroke_path(&path, color, thin);
            let mut clip = VectorPath::new();
            clip.add_rounded_rect(rect(5.8, 2.0, 4.4, 2.8), 0.9 * s);
            ctx.stroke_path(&clip, color, thin);
            ctx.draw_line(pt(5.6, 8.0), pt(10.4, 8.0), thin.width, color);
            ctx.draw_line(pt(5.6, 10.6), pt(9.2, 10.6), thin.width, color);
        }
        Icon::Trash => {
            ctx.draw_line(pt(2.8, 4.4), pt(13.2, 4.4), stroke.width, color);
            let mut handle = VectorPath::new();
            handle.add_polyline(&[pt(6.0, 4.4), pt(6.0, 2.6), pt(10.0, 2.6), pt(10.0, 4.4)]);
            ctx.stroke_path(&handle, color, thin);
            let mut body = VectorPath::new();
            body.add_polyline(&[pt(4.2, 4.4), pt(4.8, 13.4), pt(11.2, 13.4), pt(11.8, 4.4)]);
            ctx.stroke_path(&body, color, thin);
            ctx.draw_line(pt(6.8, 6.8), pt(6.8, 11.2), thin.width, color);
            ctx.draw_line(pt(9.2, 6.8), pt(9.2, 11.2), thin.width, color);
        }
        Icon::Edit => {
            path.move_to(pt(3.0, 13.0).x, pt(3.0, 13.0).y)
                .line_to(pt(3.8, 9.6).x, pt(3.8, 9.6).y)
                .line_to(pt(10.6, 2.8).x, pt(10.6, 2.8).y)
                .line_to(pt(13.2, 5.4).x, pt(13.2, 5.4).y)
                .line_to(pt(6.4, 12.2).x, pt(6.4, 12.2).y)
                .close();
            ctx.stroke_path(&path, color, thin);
            ctx.draw_line(pt(9.2, 4.2), pt(11.8, 6.8), thin.width, color);
        }
        Icon::FilePlus => {
            path.move_to(pt(3.6, 2.4).x, pt(3.6, 2.4).y)
                .line_to(pt(9.6, 2.4).x, pt(9.6, 2.4).y)
                .line_to(pt(12.4, 5.2).x, pt(12.4, 5.2).y)
                .line_to(pt(12.4, 13.6).x, pt(12.4, 13.6).y)
                .line_to(pt(3.6, 13.6).x, pt(3.6, 13.6).y)
                .close();
            ctx.stroke_path(&path, color, thin);
            ctx.draw_line(pt(8.0, 7.2), pt(8.0, 11.2), thin.width, color);
            ctx.draw_line(pt(6.0, 9.2), pt(10.0, 9.2), thin.width, color);
        }
        Icon::ExternalLink => {
            let mut box_p = VectorPath::new();
            box_p.add_polyline(&[
                pt(7.4, 3.6),
                pt(3.0, 3.6),
                pt(3.0, 13.0),
                pt(12.4, 13.0),
                pt(12.4, 8.6),
            ]);
            ctx.stroke_path(&box_p, color, thin);
            ctx.draw_line(pt(7.8, 8.2), pt(13.0, 3.0), stroke.width, color);
            let mut arrow = VectorPath::new();
            arrow.add_polyline(&[pt(9.6, 3.0), pt(13.0, 3.0), pt(13.0, 6.4)]);
            ctx.stroke_path(&arrow, color, stroke);
        }
        Icon::Sliders => {
            ctx.draw_line(pt(2.6, 4.4), pt(13.4, 4.4), thin.width, color);
            ctx.draw_line(pt(2.6, 8.0), pt(13.4, 8.0), thin.width, color);
            ctx.draw_line(pt(2.6, 11.6), pt(13.4, 11.6), thin.width, color);
            let mut k1 = VectorPath::new();
            k1.add_circle(pt(5.8, 4.4).x, pt(5.8, 4.4).y, 1.45 * s);
            ctx.fill_path(&k1, color);
            let mut k2 = VectorPath::new();
            k2.add_circle(pt(10.4, 8.0).x, pt(10.4, 8.0).y, 1.45 * s);
            ctx.fill_path(&k2, color);
            let mut k3 = VectorPath::new();
            k3.add_circle(pt(6.8, 11.6).x, pt(6.8, 11.6).y, 1.45 * s);
            ctx.fill_path(&k3, color);
        }
        Icon::Puzzle => {
            path.add_rounded_rect(rect(3.0, 4.4, 10.0, 8.8), 1.6 * s);
            ctx.stroke_path(&path, color, thin);
            let mut tab = VectorPath::new();
            tab.add_circle(pt(8.0, 3.4).x, pt(8.0, 3.4).y, 1.5 * s);
            ctx.stroke_path(&tab, color, thin);
            let mut knob = VectorPath::new();
            knob.add_circle(pt(8.0, 8.8).x, pt(8.0, 8.8).y, 1.4 * s);
            ctx.fill_path(&knob, color);
        }
        Icon::Database => {
            path.add_rounded_rect(rect(3.0, 2.8, 10.0, 3.2), 1.6 * s);
            ctx.stroke_path(&path, color, thin);
            ctx.draw_line(pt(3.0, 4.4), pt(3.0, 12.0), thin.width, color);
            ctx.draw_line(pt(13.0, 4.4), pt(13.0, 12.0), thin.width, color);
            let mut mid = VectorPath::new();
            mid.add_polyline(&[pt(3.0, 8.4), pt(5.5, 9.6), pt(10.5, 9.6), pt(13.0, 8.4)]);
            ctx.stroke_path(&mid, color, thin);
            let mut bot = VectorPath::new();
            bot.add_polyline(&[pt(3.0, 12.0), pt(5.5, 13.2), pt(10.5, 13.2), pt(13.0, 12.0)]);
            ctx.stroke_path(&bot, color, thin);
        }
        Icon::Code => {
            let mut left = VectorPath::new();
            left.add_polyline(&[pt(6.0, 4.4), pt(2.6, 8.0), pt(6.0, 11.6)]);
            ctx.stroke_path(&left, color, stroke);
            let mut right = VectorPath::new();
            right.add_polyline(&[pt(10.0, 4.4), pt(13.4, 8.0), pt(10.0, 11.6)]);
            ctx.stroke_path(&right, color, stroke);
            ctx.draw_line(pt(8.8, 3.6), pt(7.2, 12.4), thin.width, color);
        }
    }
}
