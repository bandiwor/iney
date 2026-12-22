use std::borrow::Cow;
use std::rc::Rc;

use iney_math::{Color, Corners, Edges, Point, Transform2D};
use iney_platform::CursorShape;
use iney_render::Brush;
use iney_text::{RichTextPalette, TextAlign, TextWrap};

use super::View;
use crate::scene::NodeContent;
use crate::style::{
    Align, BackdropBlurStyle, DisplayMode, GridTrack, Justify, Length, Overflow, ShadowStyle, Style,
};
use crate::{LivePoliteness, Role};

impl View {
    // ---- Layout & Sizing ----

    pub fn w(mut self, px: f32) -> Self {
        self.style.width = Length::Px(px);
        self
    }

    pub fn h(mut self, px: f32) -> Self {
        self.style.height = Length::Px(px);
        self
    }

    pub fn w_full(mut self) -> Self {
        self.style.width = Length::Fill;
        self
    }

    pub fn h_full(mut self) -> Self {
        self.style.height = Length::Fill;
        self
    }

    pub fn w_percent(mut self, pct: f32) -> Self {
        self.style.width = Length::Percent(pct);
        self
    }

    pub fn h_percent(mut self, pct: f32) -> Self {
        self.style.height = Length::Percent(pct);
        self
    }

    pub fn flex_wrap(mut self) -> Self {
        self.style.set_flex_wrap(true);
        self
    }

    pub fn min_w(mut self, px: f32) -> Self {
        self.style.extras_mut().min_width = px;
        self
    }

    pub fn min_h(mut self, px: f32) -> Self {
        self.style.extras_mut().min_height = px;
        self
    }

    pub fn max_w(mut self, px: f32) -> Self {
        self.style.extras_mut().max_width = px;
        self
    }

    pub fn max_h(mut self, px: f32) -> Self {
        self.style.extras_mut().max_height = px;
        self
    }

    pub fn flex_grow(mut self, grow: f32) -> Self {
        self.style.flex_grow = grow;
        self
    }

    pub fn gap(mut self, px: f32) -> Self {
        self.style.gap = px;
        if let NodeContent::VirtualList(vl) = &mut self.content {
            vl.state.item_gap = px.max(0.0);
        }
        self
    }

    pub fn align(mut self, align: Align) -> Self {
        self.style.align = align;
        self
    }

    pub fn align_center(mut self) -> Self {
        self.style.align = Align::Center;
        self
    }

    pub fn justify(mut self, justify: Justify) -> Self {
        self.style.justify = justify;
        self
    }

    pub fn justify_between(mut self) -> Self {
        self.style.justify = Justify::SpaceBetween;
        self
    }

    pub fn justify_center(mut self) -> Self {
        self.style.justify = Justify::Center;
        self
    }

    pub fn p(mut self, all: f32) -> Self {
        self.style.padding = Edges::all(all);
        self
    }

    pub fn padding(mut self, edges: Edges) -> Self {
        self.style.padding = edges;
        self
    }

    pub fn px(mut self, h: f32) -> Self {
        self.style.padding.left = h;
        self.style.padding.right = h;
        self
    }

    pub fn py(mut self, v: f32) -> Self {
        self.style.padding.top = v;
        self.style.padding.bottom = v;
        self
    }

    pub fn margin(mut self, edges: Edges) -> Self {
        self.style.extras_mut().margin = edges;
        self
    }

    pub fn grid_columns(mut self, tracks: Vec<GridTrack>) -> Self {
        self.style.display = DisplayMode::Grid;
        self.style.set_grid_columns(tracks);
        self
    }

    /// Responsive `auto-fit` grid (automatically adds/removes columns as container resizes).
    pub fn grid_auto_fit(mut self, min_col_width: f32) -> Self {
        self.style.display = DisplayMode::Grid;
        self.style.extras_mut().grid_auto_fit_min = min_col_width;
        self
    }

    pub fn overflow(mut self, overflow: Overflow) -> Self {
        self.style.overflow = overflow;
        self
    }

    pub fn clip(mut self) -> Self {
        self.style.overflow = Overflow::Clip;
        self
    }

    pub fn hit_slop(mut self, edges: Edges) -> Self {
        self.style.extras_mut().hit_slop = edges;
        self
    }

    /// Container query: mutates `style` dynamically based on available inline container width.
    pub fn container_query(mut self, f: impl Fn(f32, &mut Style) + 'static) -> Self {
        self.rare_mut().container_query = Some(Rc::new(f));
        self
    }

    // ---- Visuals ----

    pub fn bg(mut self, color: Color) -> Self {
        self.style.set_bg_color(color);
        self
    }

    pub fn bg_gradient(
        mut self,
        start: Point,
        end: Point,
        color_start: Color,
        color_end: Color,
    ) -> Self {
        self.style.set_background(Some(Brush::linear_gradient(
            start,
            end,
            color_start,
            color_end,
        )));
        self
    }

    pub fn hover_bg(mut self, color: Color) -> Self {
        self.rare_mut().hover_bg = Some(Brush::Solid(color));
        self
    }

    pub fn active_bg(mut self, color: Color) -> Self {
        self.rare_mut().active_bg = Some(Brush::Solid(color));
        self
    }

    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.style.border_width = width;
        self.style.border_color = color;
        self
    }

    pub fn rounded(mut self, radius: f32) -> Self {
        self.style.corners = Corners::all(radius);
        self
    }

    pub fn corners(mut self, corners: Corners) -> Self {
        self.style.corners = corners;
        self
    }

    pub fn shadow(mut self, blur_radius: f32, offset_y: f32, color: Color) -> Self {
        self.style.set_shadow(Some(ShadowStyle {
            color,
            blur_radius,
            spread: 0.0,
            offset: Point::new(0.0, offset_y),
        }));
        self
    }

    pub fn backdrop_blur(mut self, radius: f32, tint: Color) -> Self {
        self.style
            .set_backdrop_blur(Some(BackdropBlurStyle { radius, tint }));
        self
    }

    pub fn opacity(mut self, alpha: f32) -> Self {
        self.style.opacity = alpha;
        self
    }

    pub fn transform(mut self, t: Transform2D) -> Self {
        self.style.extras_mut().transform = t;
        self
    }

    pub fn focus_ring(mut self, color: Color) -> Self {
        self.style.set_focus_ring_color(Some(color));
        self
    }

    pub fn cursor(mut self, cursor: CursorShape) -> Self {
        self.cursor = cursor;
        self
    }

    // ---- Text Styling ----

    pub fn font_size(mut self, px: f32) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.size = px,
            NodeContent::RichText(d) => d.style.size = px,
            NodeContent::TextInput(d) => d.style.size = px,
            _ => {}
        }
        self
    }

    pub fn font_weight(mut self, weight: u16) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.weight = weight,
            NodeContent::RichText(d) => d.style.weight = weight,
            NodeContent::TextInput(d) => d.style.weight = weight,
            _ => {}
        }
        self
    }

    pub fn line_height(mut self, multiplier: f32) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.line_height = multiplier,
            NodeContent::RichText(d) => d.style.line_height = multiplier,
            NodeContent::TextInput(d) => d.style.line_height = multiplier,
            _ => {}
        }
        self
    }

    pub fn font_family(mut self, family: impl Into<Cow<'static, str>>) -> Self {
        let fam = family.into();
        match &mut self.content {
            NodeContent::Text(d) => d.style.family = fam,
            NodeContent::RichText(d) => d.style.family = fam,
            NodeContent::TextInput(d) => d.style.family = fam,
            _ => {}
        }
        self
    }

    pub fn text_color(mut self, color: Color) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.color = color,
            NodeContent::RichText(d) => {
                d.style.color = color;
                d.palette.text = color;
            }
            NodeContent::TextInput(d) => d.style.color = color,
            _ => {}
        }
        self
    }

    pub fn text_wrap(mut self, wrap: TextWrap) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.wrap = wrap,
            NodeContent::RichText(d) => d.style.wrap = wrap,
            _ => {}
        }
        self
    }

    pub fn text_align(mut self, align: TextAlign) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.align = align,
            NodeContent::RichText(d) => d.style.align = align,
            _ => {}
        }
        self
    }

    pub fn trim_text_box(mut self) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.style.trim_vertical_box = true,
            NodeContent::RichText(d) => d.style.trim_vertical_box = true,
            NodeContent::TextInput(d) => d.style.trim_vertical_box = true,
            _ => {}
        }
        self
    }

    /// Enables mouse-drag selection, double-click word selection, triple-click select-all,
    /// and `Ctrl+C` / `Ctrl+A` clipboard copy on read-only `text(...)` or `rich_text(...)` nodes.
    pub fn selectable(mut self) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.selectable = true,
            NodeContent::RichText(d) => d.selectable = true,
            _ => {}
        }
        self
    }

    /// Disables built-in text selection & drag-capture on `text(...)` / `rich_text(...)` nodes so
    /// clicks cleanly bubble to an enclosing custom editor or interactive row.
    pub fn non_selectable(mut self) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.selectable = false,
            NodeContent::RichText(d) => d.selectable = false,
            _ => {}
        }
        self
    }

    pub fn selection_color(mut self, color: Color) -> Self {
        match &mut self.content {
            NodeContent::Text(d) => d.selection_color = color,
            NodeContent::RichText(d) => d.palette.selection = color,
            NodeContent::TextInput(d) => d.selection_color = color,
            _ => {}
        }
        self
    }

    pub fn rich_palette(mut self, palette: RichTextPalette) -> Self {
        if let NodeContent::RichText(d) = &mut self.content {
            d.palette = palette;
            d.style.color = palette.text;
        }
        self
    }

    pub fn input_colors(mut self, placeholder: Color, caret: Color, selection: Color) -> Self {
        if let NodeContent::TextInput(d) = &mut self.content {
            d.placeholder_color = placeholder;
            d.caret_color = caret;
            d.selection_color = selection;
        }
        self
    }

    /// Enables multi-line Enter newlines inside a `text_input` (used by `text_area`).
    pub fn multiline(mut self, yes: bool) -> Self {
        if let NodeContent::TextInput(d) = &mut self.content {
            d.editor.multiline = yes;
        }
        self
    }

    // ---- Accessibility ----

    pub fn role(mut self, role: Role) -> Self {
        self.semantics.role = role;
        self
    }

    pub fn aria_label(mut self, label: impl Into<String>) -> Self {
        self.semantics.set_label(Some(label.into()));
        self
    }

    pub fn aria_description(mut self, desc: impl Into<String>) -> Self {
        self.semantics.set_description(Some(desc.into()));
        self
    }

    pub fn live(mut self, politeness: LivePoliteness) -> Self {
        self.semantics.live = politeness;
        self
    }

    pub fn focusable(mut self, yes: bool) -> Self {
        self.semantics.set_focusable(yes);
        self
    }

    /// Marks this node as the preferred initial focus target when its enclosing modal opens.
    pub fn autofocus(mut self, yes: bool) -> Self {
        if yes {
            self.semantics.set_focusable(true);
        }
        self.semantics.set_autofocus(yes);
        self
    }

    pub fn disabled(mut self, yes: bool) -> Self {
        self.semantics.set_disabled(yes);
        self
    }

    /// Marks this view inert (pointer hit-test passthrough and excluded from focus/accessibility).
    pub fn inert(mut self, yes: bool) -> Self {
        self.semantics.set_inert(yes);
        self
    }
}
