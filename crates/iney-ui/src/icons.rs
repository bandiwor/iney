//! Pure-vector, DPI-aware geometric icon library (`Icon`, `icon`, `icon_muted`, `icon_colored`,
//! `icon_reactive`) built directly on `iney-core::canvas` + `VectorPath`.
//!
//! Every icon is plotted on a unified `16×16` grid with consistent `1.5px` optical stroke weight,
//! 4x supersampled anti-aliasing, automatic GPU atlas caching (`0.0%` idle CPU), and reactive
//! theme/state color tinting — eliminating OS emoji and Unicode fallback mismatches completely.

use std::rc::Rc;

use iney_core::{CanvasContext, IntoReactive, LineCap, StrokeStyle, VectorPath, View, canvas};
use iney_math::{Color, Point, Rect};
use iney_reactive::{Memo, ReadSignal, Signal};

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
pub fn icon_reactive(
    size: f32,
    kind: impl Fn() -> Icon + 'static,
    color: impl Fn() -> Color + 'static,
) -> View {
    let kind_rc: Rc<dyn Fn() -> Icon> = Rc::new(kind);
    let color_rc: Rc<dyn Fn() -> Color> = Rc::new(color);
    let draw_kind = Rc::clone(&kind_rc);
    let draw_col = Rc::clone(&color_rc);
    let track_kind = kind_rc;
    let track_col = color_rc;
    let sz = size.max(8.0);
    canvas(move |ctx| {
        paint_icon(ctx, draw_kind(), draw_col());
    })
    .w(sz)
    .h(sz)
    .invalidate_canvas_when(move || {
        let _ = track_kind();
        let _ = track_col();
    })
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
