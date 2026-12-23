//! Scene painting into backend-agnostic `DisplayList` (SDF, shadows, blur, text, images, scrollbars).

use iney_math::{Color, Corners, Edges, Point, Rect, Transform2D};
use iney_platform::ColorScheme;
use iney_render::{
    BackdropBlur, BoxShadow, Brush, DisplayList, LinearGradient, Quad, TexturedQuad,
};
use iney_text::TextEngine;

use super::{CanvasContext, NodeContent, Scene};
use crate::NodeId;
use crate::style::{Overflow, OverlayKind};

/// Computes the exact 2D transform applied during both paint and hit-testing
/// (CSS-standard `transform-origin: center` for scales/rotations, identity passthrough for pure translations).
#[inline]
pub(super) fn effective_node_transform(rect: Rect, raw: Transform2D) -> Transform2D {
    if raw.is_identity() {
        return Transform2D::IDENTITY;
    }
    let is_pure_translation = (raw.m[0] - 1.0).abs() < 1e-6
        && raw.m[1].abs() < 1e-6
        && raw.m[2].abs() < 1e-6
        && (raw.m[3] - 1.0).abs() < 1e-6;
    if is_pure_translation {
        raw
    } else {
        let c = rect.center();
        Transform2D::translate(c.x, c.y)
            .then(raw)
            .then(Transform2D::translate(-c.x, -c.y))
    }
}

impl Scene {
    /// Pre-allocates/upserts all visible image nodes into the RGBA8 atlas BEFORE emitting any
    /// `TexturedQuad` commands so an atlas resize/growth never invalidates earlier quads in the same frame.
    fn prepare_images(&mut self, text_engine: &mut TextEngine) {
        if self.image_nodes.is_empty() {
            return;
        }
        for _pass in 0..2 {
            let start_gen = text_engine.rgba_atlas_generation();
            let count = self.image_nodes.len();
            for i in 0..count {
                let id = self.image_nodes[i];
                let rect = self.rects[id.index as usize];
                let dpi_scale = self.scale_factor;
                let Some(n) = self.node_mut(id) else {
                    continue;
                };
                if !n.is_displayed() {
                    continue;
                }
                match &mut n.content {
                    NodeContent::Image(img) => {
                        if !img.has_valid_pixels() {
                            img.atlas_slot = None;
                            img.dirty = false;
                            continue;
                        }
                        let stale = img
                            .atlas_slot
                            .is_none_or(|(_, g, _)| g != text_engine.rgba_atlas_generation());
                        if img.dirty || stale {
                            let prev = img.atlas_slot.map(|(_, g, a)| (g, a));
                            img.atlas_slot = text_engine
                                .upsert_rgba_image(prev, img.width, img.height, &img.rgba);
                            img.dirty = false;
                        }
                    }
                    NodeContent::Canvas(canvas) => {
                        let needs_redraw = canvas.dirty
                            || canvas.last_bounds != rect
                            || (canvas.last_scale - dpi_scale).abs() > 1e-4;
                        if needs_redraw && rect.width() >= 1.0 && rect.height() >= 1.0 {
                            canvas.cached_commands.clear(Color::TRANSPARENT);
                            canvas.has_vector_pixels = false;
                            let mut ctx = CanvasContext::new(
                                rect,
                                dpi_scale,
                                &mut canvas.cached_commands,
                                &mut canvas.vector_buf,
                                &mut canvas.has_vector_pixels,
                            );
                            (canvas.draw)(&mut ctx);
                            canvas.last_bounds = rect;
                            canvas.last_scale = dpi_scale;
                            canvas.dirty = false;
                            canvas.vector_dirty = canvas.has_vector_pixels;
                            if !canvas.has_vector_pixels {
                                canvas.vector_atlas_slot = None;
                            }
                        }
                        if canvas.has_vector_pixels
                            && let Some(buf) = canvas.vector_buf.as_ref()
                        {
                            let stale = canvas
                                .vector_atlas_slot
                                .is_none_or(|(_, g, _)| g != text_engine.rgba_atlas_generation());
                            if canvas.vector_dirty || stale {
                                let prev = canvas.vector_atlas_slot.map(|(_, g, a)| (g, a));
                                canvas.vector_atlas_slot = text_engine.upsert_rgba_image(
                                    prev,
                                    buf.width(),
                                    buf.height(),
                                    buf.pixels(),
                                );
                                canvas.vector_dirty = false;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if text_engine.rgba_atlas_generation() == start_gen {
                break;
            }
        }
    }

    pub fn paint(&mut self, text_engine: &mut TextEngine, list: &mut DisplayList) {
        let Some(root) = self.root else {
            self.needs_redraw = false;
            return;
        };
        let viewport_clip = Rect::from_origin_size(Point::ZERO, self.viewport);
        let clear_color = list.clear_color;

        // Record the frame display list, re-recording once if a glyph or image shelf atlas grew
        // or cleared mid-frame (e.g. rapid font-size zooming) so earlier quads never sample stale
        // UV coordinates or blank pages on screen.
        for attempt in 0..2 {
            let epoch_before = text_engine.atlas_epoch();
            let rgba_gen_before = text_engine.rgba_atlas_generation();
            self.prepare_images(text_engine);
            let mut overlays = Vec::new();
            self.paint_node(root, viewport_clip, text_engine, list, &mut overlays);

            for overlay_id in overlays {
                self.paint_overlay(overlay_id, viewport_clip, text_engine, list);
            }

            // Paint active internal UI drag ghost pill floating above everything (including overlays).
            if let Some(drag) = self.active_ui_drag.clone() {
                let valid = drag.hovered_target.is_some();
                let (bg, border, fg) = match self.preferences.color_scheme {
                    ColorScheme::Dark => (
                        Color::oklch(0.24, 0.03, 255.0).with_alpha(0.94),
                        if valid {
                            Color::oklch(0.74, 0.17, 255.0)
                        } else {
                            Color::oklch(0.48, 0.02, 255.0)
                        },
                        Color::oklch(0.96, 0.01, 255.0),
                    ),
                    ColorScheme::Light => (
                        Color::oklch(0.98, 0.01, 255.0).with_alpha(0.96),
                        if valid {
                            Color::oklch(0.48, 0.21, 255.0)
                        } else {
                            Color::oklch(0.72, 0.02, 255.0)
                        },
                        Color::oklch(0.18, 0.015, 255.0),
                    ),
                };
                let label = if drag.payload.label.is_empty() {
                    drag.payload.data.as_str()
                } else {
                    drag.payload.label.as_str()
                };
                let style = iney_text::TextStyle {
                    size: 13.0,
                    weight: 600,
                    color: fg,
                    wrap: iney_text::TextWrap::NoWrap,
                    trim_vertical_box: true,
                    ..iney_text::TextStyle::default()
                };
                let shaped = text_engine.shape(label, &style, Some(240.0), self.scale_factor);
                let pill_w = (shaped.logical_size.width + 22.0).clamp(64.0, 264.0);
                let pill_h = (shaped.logical_size.height + 14.0).max(30.0);
                let gx =
                    (drag.pos.x + 14.0).clamp(4.0, (self.viewport.width - pill_w - 4.0).max(4.0));
                let gy =
                    (drag.pos.y + 14.0).clamp(4.0, (self.viewport.height - pill_h - 4.0).max(4.0));
                let pill_rect = Rect::new(gx, gy, pill_w, pill_h);
                list.push_shadow(BoxShadow {
                    bounds: pill_rect,
                    corners: Corners::all(9.0),
                    color: Color::BLACK.with_alpha(0.28),
                    blur_radius: 14.0,
                    spread: 0.0,
                    offset: Point::new(0.0, 6.0),
                });
                list.push_solid_quad(pill_rect, Corners::all(9.0), bg, border, 1.5);
                text_engine.paint(
                    &shaped,
                    Point::new(gx + 11.0, gy + (pill_h - shaped.logical_size.height) * 0.5),
                    Some(fg),
                    list,
                );
            }

            if (text_engine.atlas_epoch() == epoch_before
                && text_engine.rgba_atlas_generation() == rgba_gen_before)
                || attempt == 1
            {
                break;
            }
            list.clear(clear_color);
        }
        // Current scene state has now been painted; only subsequent mutations/patches should request another frame.
        self.needs_redraw = false;
    }

    fn paint_overlay(
        &mut self,
        overlay_id: NodeId,
        viewport_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
    ) {
        if !self
            .node(overlay_id)
            .is_some_and(super::SceneNode::is_displayed)
        {
            return;
        }
        if let Some(OverlayKind::ModalDialog { scrim, .. }) =
            self.node(overlay_id).map(|n| n.style.overlay())
            && scrim.a > 0.001
        {
            list.push_solid_quad(viewport_clip, Corners::ZERO, scrim, Color::TRANSPARENT, 0.0);
        }
        let mut nested = Vec::new();
        self.paint_node_inner(overlay_id, viewport_clip, text_engine, list, &mut nested);
        for nested_id in nested {
            self.paint_overlay(nested_id, viewport_clip, text_engine, list);
        }
    }

    fn paint_node(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
        overlays: &mut Vec<NodeId>,
    ) {
        let Some((displayed, overlay)) =
            self.node(id).map(|n| (n.is_displayed(), n.style.overlay()))
        else {
            return;
        };
        if !displayed {
            return;
        }
        if !matches!(overlay, OverlayKind::None) {
            overlays.push(id);
            return;
        }
        self.paint_node_inner(id, parent_clip, text_engine, list, overlays);
    }

    fn paint_node_inner(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
        overlays: &mut Vec<NodeId>,
    ) {
        let rect = self.rect_unchecked(id);
        let prefs = self.preferences;

        // Paint the node itself under a single mutable borrow: zero `Style` or `children` clones!
        let (
            clips,
            pushed_opacity,
            pushed_transform,
            overflow,
            child_clip,
            child_count,
            virtual_children,
        ) = {
            let Some(n) = self.node_mut(id) else {
                return;
            };
            let style = &n.style;
            let shadow = style.shadow();
            let raw_transform = style.transform();
            if rect.is_empty() || style.opacity <= 0.001 {
                return;
            }
            if raw_transform.is_identity() && !rect.intersects(parent_clip) && shadow.is_none() {
                return;
            }

            let pushed_transform = !raw_transform.is_identity();
            if pushed_transform {
                list.push_transform(effective_node_transform(rect, raw_transform));
            }
            let pushed_opacity = style.opacity < 0.999;
            if pushed_opacity {
                list.push_opacity(style.opacity);
            }

            // 1. Shadow (drawn outside element clip).
            if let Some(sh) = shadow
                && !prefs.high_contrast
            {
                list.push_shadow(BoxShadow {
                    bounds: rect,
                    corners: style.corners,
                    color: sh.color,
                    blur_radius: sh.blur_radius,
                    spread: sh.spread,
                    offset: sh.offset,
                });
            }

            // 2. Bounded Dual-Kawase backdrop blur (glassmorphism).
            if let Some(blur) = style.backdrop_blur() {
                list.push_backdrop_blur(BackdropBlur {
                    bounds: rect,
                    corners: style.corners,
                    radius: blur.radius,
                    tint: blur.tint,
                });
            }

            // 3. Background & border (compositing hover / active states cleanly).
            let effective_border_w = if prefs.high_contrast && shadow.is_some() {
                style.border_width.max(1.5)
            } else {
                style.border_width
            };

            let interaction = n.interaction;
            let override_bg = n.rare.as_deref().and_then(|r| {
                if interaction.drop_hovered() && r.drop_bg.is_some() {
                    r.drop_bg.as_ref()
                } else if interaction.pressed() && r.active_bg.is_some() {
                    r.active_bg.as_ref()
                } else if interaction.hovered() && r.hover_bg.is_some() {
                    r.hover_bg.as_ref()
                } else {
                    None
                }
            });
            let (effective_border_color, effective_border_w) = if interaction.drop_hovered() {
                let drop_accent = match prefs.color_scheme {
                    ColorScheme::Dark => Color::oklch(0.75, 0.18, 255.0),
                    ColorScheme::Light => Color::oklch(0.46, 0.22, 255.0),
                };
                (drop_accent, effective_border_w.max(2.0))
            } else {
                (style.border_color, effective_border_w)
            };

            if let Some(brush) = override_bg {
                match brush {
                    Brush::Solid(c) => {
                        if c.a > 0.001 || effective_border_w > 0.01 {
                            list.push_solid_quad(
                                rect,
                                style.corners,
                                *c,
                                effective_border_color,
                                effective_border_w,
                            );
                        }
                    }
                    Brush::LinearGradient(g) => list.push_quad(Quad {
                        bounds: rect,
                        corners: style.corners,
                        fill: Brush::LinearGradient(g.clone()),
                        border_color: effective_border_color,
                        border_width: effective_border_w,
                    }),
                }
            } else if style.has_bg() {
                if let Some(grad) = style.bg_gradient() {
                    list.push_quad(Quad {
                        bounds: rect,
                        corners: style.corners,
                        fill: Brush::LinearGradient(Box::new(grad)),
                        border_color: effective_border_color,
                        border_width: effective_border_w,
                    });
                } else if style.bg_color.a > 0.001 || effective_border_w > 0.01 {
                    list.push_solid_quad(
                        rect,
                        style.corners,
                        style.bg_color,
                        effective_border_color,
                        effective_border_w,
                    );
                }
            } else if effective_border_w > 0.01 {
                list.push_solid_quad(
                    rect,
                    style.corners,
                    Color::TRANSPARENT,
                    effective_border_color,
                    effective_border_w,
                );
            }

            // 4. Focus-visible ring (WCAG 2.4.7 / 1.4.11: distinct from click focus, outside clip!).
            if interaction.focus_visible() {
                let ring_color =
                    style
                        .focus_ring_color()
                        .unwrap_or_else(|| match prefs.color_scheme {
                            ColorScheme::Dark => Color::oklch(0.78, 0.16, 235.0),
                            ColorScheme::Light => Color::oklch(0.45, 0.22, 255.0),
                        });
                let ring_rect = rect.outset(Edges::all(3.0));
                list.push_solid_quad(
                    ring_rect,
                    Corners::new(
                        style.corners.top_left + 3.0,
                        style.corners.top_right + 3.0,
                        style.corners.bottom_right + 3.0,
                        style.corners.bottom_left + 3.0,
                    ),
                    Color::TRANSPARENT,
                    ring_color,
                    2.0,
                );
            }

            // 5. Clip overflow containers and paint leaf content.
            let overflow = style.overflow;
            let clips = overflow != Overflow::Visible;
            let child_clip = if clips {
                list.push_clip(rect, style.corners);
                parent_clip.intersection(rect)
            } else {
                parent_clip
            };

            let text_origin = Point::new(
                rect.left() + style.padding.left,
                rect.top() + style.padding.top,
            );
            let corners = style.corners;

            let virtual_children: Option<usize> = match &mut n.content {
                NodeContent::Container => None,
                NodeContent::Text(data) => {
                    if let Some(shaped) = &data.cached {
                        if let Some((start, end)) = data.selection_range() {
                            let line_h = data.style.size * data.style.line_height;
                            for r in shaped.selection_rects(start, end, line_h) {
                                list.push_solid_quad(
                                    Rect::new(
                                        text_origin.x + r.x(),
                                        text_origin.y + r.y(),
                                        r.width(),
                                        r.height(),
                                    ),
                                    Corners::all(3.0),
                                    data.selection_color,
                                    Color::TRANSPARENT,
                                    0.0,
                                );
                            }
                        }
                        text_engine.paint(shaped, text_origin, Some(data.style.color), list);
                    }
                    None
                }
                NodeContent::RichText(data) => {
                    if let Some(shaped) = &data.cached {
                        let line_h = data.style.size * data.style.line_height;
                        let sel = data.selection_range();
                        text_engine.paint_rich(
                            shaped,
                            &data.rich,
                            text_origin,
                            line_h,
                            &data.revealed_spoilers,
                            data.hovered_link.as_deref(),
                            sel,
                            &data.palette,
                            list,
                        );
                    }
                    None
                }
                NodeContent::TextInput(data) => {
                    if let Some(shaped) = &data.cached {
                        let is_empty = data.editor.is_display_empty();
                        let inner_h = (rect.height() - style.padding.vertical_sum()).max(0.0);
                        let y_off = text_input_y_offset(
                            inner_h,
                            data.editor.multiline,
                            shaped.logical_size.height,
                        );
                        let input_origin = Point::new(text_origin.x, text_origin.y + y_off);
                        let scaled_size = data.style.size * prefs.text_scale;
                        let line_h = scaled_size * data.style.line_height;
                        let trimmed_single = !data.editor.multiline && data.style.trim_vertical_box;
                        let bar_h = if trimmed_single {
                            (scaled_size * 1.25).max(shaped.logical_size.height + 4.0)
                        } else {
                            line_h
                        };
                        let bar_y = if trimmed_single {
                            (shaped.logical_size.height - bar_h) * 0.5
                        } else {
                            0.0
                        };

                        if interaction.focused() && data.editor.has_selection() {
                            let sel = data.editor.selection();
                            for r in shaped.selection_rects(sel.start, sel.end, line_h) {
                                let (ry, rh) = if trimmed_single {
                                    (bar_y, bar_h)
                                } else {
                                    (r.y(), r.height())
                                };
                                list.push_solid_quad(
                                    Rect::new(
                                        input_origin.x + r.x(),
                                        input_origin.y + ry,
                                        r.width(),
                                        rh,
                                    ),
                                    Corners::all(3.0),
                                    data.selection_color,
                                    Color::TRANSPARENT,
                                    0.0,
                                );
                            }
                        }
                        let paint_origin = if is_empty && interaction.focused() {
                            Point::new(input_origin.x + 4.0, input_origin.y)
                        } else {
                            input_origin
                        };
                        let ink = if is_empty {
                            data.placeholder_color
                        } else {
                            data.style.color
                        };
                        text_engine.paint(shaped, paint_origin, Some(ink), list);
                        if interaction.focused() {
                            let caret = if is_empty {
                                Rect::new(0.0, bar_y, 1.75, bar_h)
                            } else {
                                let raw = shaped.caret_rect(data.editor.caret(), line_h);
                                if trimmed_single {
                                    Rect::new(raw.x(), bar_y, 1.75, bar_h)
                                } else {
                                    raw
                                }
                            };
                            list.push_solid_quad(
                                Rect::new(
                                    input_origin.x + caret.x(),
                                    input_origin.y + caret.y(),
                                    1.75,
                                    caret.height(),
                                ),
                                Corners::all(1.0),
                                data.caret_color,
                                Color::TRANSPARENT,
                                0.0,
                            );
                        }
                    }
                    None
                }
                NodeContent::VirtualList(vl) => Some(vl.last_positions.len()),
                NodeContent::Image(img) => {
                    if img.has_valid_pixels() {
                        if img.dirty || img.atlas_slot.is_none() {
                            let prev = img.atlas_slot.map(|(_, g, a)| (g, a));
                            img.atlas_slot = text_engine
                                .upsert_rgba_image(prev, img.width, img.height, &img.rgba);
                            img.dirty = false;
                        }
                        if let Some((tex_id, _, alloc)) = img.atlas_slot {
                            list.push_textured_quad(TexturedQuad {
                                bounds: rect,
                                uv: alloc.uv,
                                texture: tex_id,
                                tint: Color::WHITE,
                                corners,
                                is_alpha_mask: false,
                            });
                        }
                    } else {
                        img.atlas_slot = None;
                        img.dirty = false;
                    }
                    None
                }
                NodeContent::Canvas(canvas) => {
                    list.push_clip(rect, corners);
                    if canvas.has_vector_pixels
                        && let Some((tex_id, _, alloc)) = canvas.vector_atlas_slot
                    {
                        list.push_textured_quad(TexturedQuad {
                            bounds: rect,
                            uv: alloc.uv,
                            texture: tex_id,
                            tint: Color::WHITE,
                            corners,
                            is_alpha_mask: false,
                        });
                    }
                    list.append_from(&canvas.cached_commands);
                    list.pop_clip();
                    None
                }
            };

            (
                clips,
                pushed_opacity,
                pushed_transform,
                overflow,
                child_clip,
                n.children.len(),
                virtual_children,
            )
        };

        if let Some(vcount) = virtual_children {
            for i in 0..vcount {
                let cid = self.node(id).and_then(|n| {
                    if let NodeContent::VirtualList(vl) = &n.content {
                        vl.last_positions
                            .get(i)
                            .and_then(|&(idx, _)| vl.visible_slots.get(&idx).copied())
                    } else {
                        None
                    }
                });
                if let Some(cid) = cid {
                    self.paint_node(cid, child_clip, text_engine, list, overlays);
                }
            }
        } else {
            for i in 0..child_count {
                let Some(cid) = self.node(id).and_then(|n| n.children.get(i).copied()) else {
                    break;
                };
                self.paint_node(cid, child_clip, text_engine, list, overlays);
            }
        }

        // Scroll shadows + WCAG-contrast overlay scrollbar thumb for scrollable containers.
        if matches!(overflow, Overflow::ScrollY | Overflow::ScrollBoth)
            && let Some(n) = self.node(id)
        {
            let content_h = n.scroll_content_size().height;
            let view_h = rect.height();
            if content_h > view_h + 1.0 {
                let max_scroll = (content_h - view_h).max(1.0);
                let scroll_y = n.scroll_offset().y.clamp(0.0, max_scroll);
                let shadow_tint = match self.preferences.color_scheme {
                    ColorScheme::Dark => Color::BLACK.with_alpha(0.32),
                    ColorScheme::Light => Color::BLACK.with_alpha(0.14),
                };
                if scroll_y > 1.0 {
                    list.push_gradient_quad(
                        Rect::new(rect.left(), rect.top(), rect.width(), 12.0),
                        Corners::ZERO,
                        LinearGradient {
                            start: Point::new(rect.left(), rect.top()),
                            end: Point::new(rect.left(), rect.top() + 12.0),
                            color_start: shadow_tint,
                            color_end: Color::TRANSPARENT,
                        },
                    );
                }
                if scroll_y < max_scroll - 1.0 {
                    list.push_gradient_quad(
                        Rect::new(rect.left(), rect.bottom() - 12.0, rect.width(), 12.0),
                        Corners::ZERO,
                        LinearGradient {
                            start: Point::new(rect.left(), rect.bottom() - 12.0),
                            end: Point::new(rect.left(), rect.bottom()),
                            color_start: Color::TRANSPARENT,
                            color_end: shadow_tint,
                        },
                    );
                }
                let track_pad = 4.0;
                let track_h = view_h - track_pad * 2.0;
                if track_h >= 10.0 {
                    let min_thumb = 28.0_f32.min(track_h);
                    let thumb_h = ((view_h / content_h) * track_h).clamp(min_thumb, track_h);
                    let thumb_y =
                        rect.top() + track_pad + (scroll_y / max_scroll) * (track_h - thumb_h);
                    let thumb_w = if self.preferences.high_contrast {
                        8.0
                    } else {
                        6.0
                    };
                    let thumb_color = match (
                        self.preferences.color_scheme,
                        self.preferences.high_contrast,
                    ) {
                        (ColorScheme::Dark, true) => Color::oklch(0.82, 0.02, 255.0),
                        (ColorScheme::Dark, false) => {
                            Color::oklch(0.68, 0.02, 255.0).with_alpha(0.55)
                        }
                        (ColorScheme::Light, true) => Color::oklch(0.28, 0.02, 255.0),
                        (ColorScheme::Light, false) => {
                            Color::oklch(0.45, 0.02, 255.0).with_alpha(0.50)
                        }
                    };
                    list.push_solid_quad(
                        Rect::new(rect.right() - thumb_w - 3.0, thumb_y, thumb_w, thumb_h),
                        Corners::all(thumb_w * 0.5),
                        thumb_color,
                        Color::TRANSPARENT,
                        0.0,
                    );
                }
            }
        }

        if clips {
            list.pop_clip();
        }
        if pushed_opacity {
            list.pop_opacity();
        }
        if pushed_transform {
            list.pop_transform();
        }
    }
}

/// Vertical centering offset for single-line `TextInput` content inside its padded inner height.
#[inline]
pub(super) fn text_input_y_offset(inner_h: f32, multiline: bool, shaped_h: f32) -> f32 {
    if !multiline && inner_h > shaped_h + 0.5 {
        (inner_h - shaped_h) * 0.5
    } else {
        0.0
    }
}
