//! Scene painting into backend-agnostic `DisplayList` (SDF, shadows, blur, text, images, scrollbars).

use iney_math::{Color, Corners, Edges, Point, Rect, Transform2D};
use iney_platform::ColorScheme;
use iney_render::{
    BackdropBlur, BoxShadow, Brush, DisplayList, LinearGradient, Quad, TexturedQuad,
};
use iney_text::TextEngine;

use super::{NodeContent, Scene};
use crate::NodeId;
use crate::style::{Overflow, OverlayKind};

impl Scene {
    pub fn paint(&mut self, text_engine: &mut TextEngine, list: &mut DisplayList) {
        let Some(root) = self.root else {
            return;
        };
        let viewport_clip = Rect::from_origin_size(Point::ZERO, self.viewport);
        let mut overlays = Vec::new();
        self.paint_node(root, viewport_clip, text_engine, list, &mut overlays);

        for overlay_id in overlays {
            self.paint_overlay(overlay_id, viewport_clip, text_engine, list);
        }
    }

    fn paint_overlay(
        &mut self,
        overlay_id: NodeId,
        viewport_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
    ) {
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
        let Some((visible, overlay)) = self.node(id).map(|n| (n.is_visible(), n.style.overlay()))
        else {
            return;
        };
        if !visible {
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
            if rect.is_empty() || style.opacity <= 0.001 {
                return;
            }
            if !rect.intersects(parent_clip) && shadow.is_none() {
                return;
            }

            let raw_transform = style.transform();
            let pushed_transform = !raw_transform.is_identity();
            if pushed_transform {
                // CSS-standard `transform-origin: center`: pure translations pass through untouched,
                // while scales and rotations pivot cleanly around the node's layout center.
                let is_pure_translation = (raw_transform.m[0] - 1.0).abs() < 1e-6
                    && raw_transform.m[1].abs() < 1e-6
                    && raw_transform.m[2].abs() < 1e-6
                    && (raw_transform.m[3] - 1.0).abs() < 1e-6;
                let transform = if is_pure_translation {
                    raw_transform
                } else {
                    let c = rect.center();
                    Transform2D::translate(c.x, c.y)
                        .then(raw_transform)
                        .then(Transform2D::translate(-c.x, -c.y))
                };
                list.push_transform(transform);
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
                if interaction.pressed() && r.active_bg.is_some() {
                    r.active_bg.as_ref()
                } else if interaction.hovered() && r.hover_bg.is_some() {
                    r.hover_bg.as_ref()
                } else {
                    None
                }
            });

            if let Some(brush) = override_bg {
                match brush {
                    Brush::Solid(c) => list.push_solid_quad(
                        rect,
                        style.corners,
                        *c,
                        style.border_color,
                        effective_border_w,
                    ),
                    Brush::LinearGradient(g) => list.push_quad(Quad {
                        bounds: rect,
                        corners: style.corners,
                        fill: Brush::LinearGradient(g.clone()),
                        border_color: style.border_color,
                        border_width: effective_border_w,
                    }),
                }
            } else if style.has_bg() {
                if let Some(grad) = style.bg_gradient() {
                    list.push_quad(Quad {
                        bounds: rect,
                        corners: style.corners,
                        fill: Brush::LinearGradient(Box::new(grad)),
                        border_color: style.border_color,
                        border_width: effective_border_w,
                    });
                } else {
                    list.push_solid_quad(
                        rect,
                        style.corners,
                        style.bg_color,
                        style.border_color,
                        effective_border_w,
                    );
                }
            } else if effective_border_w > 0.01 {
                list.push_solid_quad(
                    rect,
                    style.corners,
                    Color::TRANSPARENT,
                    style.border_color,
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

            let virtual_children: Option<Vec<NodeId>> = match &mut n.content {
                NodeContent::Container => None,
                NodeContent::Text(data) => {
                    if let Some(shaped) = &data.cached {
                        text_engine.paint(shaped, text_origin, Some(data.style.color), list);
                    }
                    None
                }
                NodeContent::TextInput(data) => {
                    if let Some(shaped) = &data.cached {
                        let is_empty = data.editor.display_text().is_empty();
                        if interaction.focused() && data.editor.has_selection() {
                            let sel = data.editor.selection();
                            let line_h = data.style.size * data.style.line_height;
                            for r in shaped.selection_rects(sel.start, sel.end, line_h) {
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
                        let paint_origin = if is_empty && interaction.focused() {
                            Point::new(text_origin.x + 4.0, text_origin.y)
                        } else {
                            text_origin
                        };
                        let ink = if is_empty {
                            data.placeholder_color
                        } else {
                            data.style.color
                        };
                        text_engine.paint(shaped, paint_origin, Some(ink), list);
                        if interaction.focused() {
                            let line_h = data.style.size * data.style.line_height;
                            let caret = if is_empty {
                                Rect::new(0.0, 0.0, 1.75, line_h)
                            } else {
                                shaped.caret_rect(data.editor.caret(), line_h)
                            };
                            list.push_solid_quad(
                                Rect::new(
                                    text_origin.x + caret.x(),
                                    text_origin.y + caret.y(),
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
                NodeContent::VirtualList(vl) => Some(
                    vl.last_positions
                        .iter()
                        .filter_map(|&(idx, _)| vl.visible_slots.get(&idx).copied())
                        .collect(),
                ),
                NodeContent::Image(img) => {
                    if (img.dirty || img.atlas_slot.is_none()) && img.width > 0 && img.height > 0 {
                        let prev = img.atlas_slot.map(|(_, g, a)| (g, a));
                        img.atlas_slot =
                            text_engine.upsert_rgba_image(prev, img.width, img.height, &img.rgba);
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

        if let Some(vchildren) = virtual_children {
            for cid in vchildren {
                self.paint_node(cid, child_clip, text_engine, list, overlays);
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
                let track_h = (view_h - track_pad * 2.0).max(20.0);
                let thumb_h = ((view_h / content_h) * track_h).clamp(28.0, track_h);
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
                    (ColorScheme::Dark, false) => Color::oklch(0.68, 0.02, 255.0).with_alpha(0.55),
                    (ColorScheme::Light, true) => Color::oklch(0.28, 0.02, 255.0),
                    (ColorScheme::Light, false) => Color::oklch(0.45, 0.02, 255.0).with_alpha(0.50),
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
