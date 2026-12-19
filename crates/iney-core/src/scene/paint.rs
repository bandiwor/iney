//! Scene painting into backend-agnostic `DisplayList` (SDF, shadows, blur, text, images, scrollbars).

use iney_math::{Color, Corners, Edges, Point, Rect};
use iney_platform::ColorScheme;
use iney_render::{BackdropBlur, BoxShadow, Brush, DisplayList, Quad, RenderCmd, TexturedQuad};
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
            if let Some(OverlayKind::ModalDialog { scrim, .. }) =
                self.node(overlay_id).map(|n| n.style.overlay)
                && scrim.a > 0.001
            {
                list.push(RenderCmd::Quad(Quad {
                    bounds: viewport_clip,
                    corners: Corners::ZERO,
                    fill: Brush::Solid(scrim),
                    border_color: Color::TRANSPARENT,
                    border_width: 0.0,
                }));
            }
            self.paint_node_unchecked(overlay_id, viewport_clip, text_engine, list);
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
        let Some((visible, overlay)) = self.node(id).map(|n| (n.visible, n.style.overlay)) else {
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

    fn paint_node_unchecked(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
    ) {
        let mut nested = Vec::new();
        self.paint_node_inner(id, parent_clip, text_engine, list, &mut nested);
    }

    fn paint_node_inner(
        &mut self,
        id: NodeId,
        parent_clip: Rect,
        text_engine: &mut TextEngine,
        list: &mut DisplayList,
        overlays: &mut Vec<NodeId>,
    ) {
        let Some((rect, style, interaction, hover_bg, active_bg, children)) =
            self.node(id).map(|n| {
                (
                    n.computed_rect,
                    n.style.clone(),
                    n.interaction,
                    n.hover_bg,
                    n.active_bg,
                    n.children.clone(),
                )
            })
        else {
            return;
        };

        if rect.is_empty() || style.opacity <= 0.001 {
            return;
        }
        if !rect.intersects(parent_clip) && style.shadow.is_none() {
            return;
        }

        let pushed_transform = !style.transform.is_identity();
        if pushed_transform {
            list.push(RenderCmd::PushTransform(style.transform));
        }
        let pushed_opacity = style.opacity < 0.999;
        if pushed_opacity {
            list.push(RenderCmd::PushOpacity(style.opacity));
        }

        // 1. Shadow (drawn outside element clip).
        if let Some(sh) = style.shadow
            && !self.preferences.high_contrast
        {
            list.push(RenderCmd::Shadow(BoxShadow {
                bounds: rect,
                corners: style.corners,
                color: sh.color,
                blur_radius: sh.blur_radius,
                spread: sh.spread,
                offset: sh.offset,
            }));
        }

        // 2. Bounded Dual-Kawase backdrop blur (glassmorphism).
        if let Some(blur) = style.backdrop_blur {
            list.push(RenderCmd::BackdropBlur(BackdropBlur {
                bounds: rect,
                corners: style.corners,
                radius: blur.radius,
                tint: blur.tint,
            }));
        }

        // 3. Background & border (compositing hover / active states cleanly).
        let effective_bg = if interaction.pressed && active_bg.is_some() {
            active_bg
        } else if interaction.hovered && hover_bg.is_some() {
            hover_bg
        } else {
            style.background
        };
        let effective_border_w = if self.preferences.high_contrast && style.shadow.is_some() {
            style.border_width.max(1.5)
        } else {
            style.border_width
        };

        if effective_bg.is_some() || effective_border_w > 0.01 {
            list.push(RenderCmd::Quad(Quad {
                bounds: rect,
                corners: style.corners,
                fill: effective_bg.unwrap_or(Brush::Solid(Color::TRANSPARENT)),
                border_color: style.border_color,
                border_width: effective_border_w,
            }));
        }

        // 4. Focus-visible ring (WCAG 2.4.7 / 1.4.11: distinct from click focus, outside clip!).
        if interaction.focus_visible {
            let ring_color =
                style
                    .focus_ring_color
                    .unwrap_or_else(|| match self.preferences.color_scheme {
                        ColorScheme::Dark => Color::oklch(0.78, 0.16, 235.0),
                        ColorScheme::Light => Color::oklch(0.45, 0.22, 255.0),
                    });
            let ring_rect = rect.outset(Edges::all(3.0));
            list.push(RenderCmd::Quad(Quad {
                bounds: ring_rect,
                corners: Corners::new(
                    style.corners.top_left + 3.0,
                    style.corners.top_right + 3.0,
                    style.corners.bottom_right + 3.0,
                    style.corners.bottom_left + 3.0,
                ),
                fill: Brush::Solid(Color::TRANSPARENT),
                border_color: ring_color,
                border_width: 2.0,
            }));
        }

        // 5. Clip overflow containers and paint content/children.
        let clips = style.overflow != Overflow::Visible;
        let child_clip = if clips {
            list.push(RenderCmd::PushClip {
                rect,
                corners: style.corners,
            });
            parent_clip.intersection(rect)
        } else {
            parent_clip
        };

        let text_origin = Point::new(
            rect.left() + style.padding.left,
            rect.top() + style.padding.top,
        );

        // Paint leaf content or virtual list items.
        let virtual_children: Option<Vec<NodeId>> = if let Some(n) = self.node_mut(id) {
            match &mut n.content {
                NodeContent::Container => None,
                NodeContent::Text { cached, .. } => {
                    if let Some(shaped) = cached {
                        text_engine.paint(shaped, text_origin, None, list);
                    }
                    None
                }
                NodeContent::TextInput {
                    editor,
                    style: tstyle,
                    caret_color,
                    selection_color,
                    cached,
                    ..
                } => {
                    if let Some(shaped) = cached {
                        if interaction.focused && editor.has_selection() {
                            let sel = editor.selection();
                            let r0 = shaped.caret_rect(sel.start, tstyle.size * tstyle.line_height);
                            let r1 = shaped.caret_rect(sel.end, tstyle.size * tstyle.line_height);
                            let sel_rect = Rect::new(
                                text_origin.x + r0.x().min(r1.x()),
                                text_origin.y + r0.y(),
                                (r1.x() - r0.x()).abs().max(4.0),
                                r0.height(),
                            );
                            list.push(RenderCmd::Quad(Quad {
                                bounds: sel_rect,
                                corners: Corners::all(3.0),
                                fill: Brush::Solid(*selection_color),
                                border_color: Color::TRANSPARENT,
                                border_width: 0.0,
                            }));
                        }
                        text_engine.paint(shaped, text_origin, None, list);
                        if interaction.focused {
                            let caret = if editor.display_text().is_empty() {
                                Rect::new(0.0, 0.0, 2.0, tstyle.size * tstyle.line_height)
                            } else {
                                shaped.caret_rect(editor.caret(), tstyle.size * tstyle.line_height)
                            };
                            list.push(RenderCmd::Quad(Quad {
                                bounds: Rect::new(
                                    text_origin.x + caret.x(),
                                    text_origin.y + caret.y(),
                                    2.0,
                                    caret.height(),
                                ),
                                corners: Corners::all(1.0),
                                fill: Brush::Solid(*caret_color),
                                border_color: Color::TRANSPARENT,
                                border_width: 0.0,
                            }));
                        }
                    }
                    None
                }
                NodeContent::VirtualList {
                    visible_slots,
                    last_positions,
                    ..
                } => Some(
                    last_positions
                        .iter()
                        .filter_map(|&(idx, _)| visible_slots.get(&idx).copied())
                        .collect(),
                ),
                NodeContent::Image {
                    width,
                    height,
                    rgba,
                    dirty,
                    atlas_slot,
                } => {
                    if (*dirty || atlas_slot.is_none()) && *width > 0 && *height > 0 {
                        let prev = atlas_slot.map(|(_, g, a)| (g, a));
                        *atlas_slot = text_engine.upsert_rgba_image(prev, *width, *height, rgba);
                        *dirty = false;
                    }
                    if let Some((tex_id, _, alloc)) = *atlas_slot {
                        list.push(RenderCmd::TexturedQuad(TexturedQuad {
                            bounds: rect,
                            uv: alloc.uv,
                            texture: tex_id,
                            tint: Color::WHITE,
                            corners: style.corners,
                            is_alpha_mask: false,
                        }));
                    }
                    None
                }
            }
        } else {
            None
        };

        if let Some(vchildren) = virtual_children {
            for cid in vchildren {
                self.paint_node(cid, child_clip, text_engine, list, overlays);
            }
        } else {
            for cid in children {
                self.paint_node(cid, child_clip, text_engine, list, overlays);
            }
        }

        // Scroll shadows + WCAG-contrast overlay scrollbar thumb for scrollable containers.
        if matches!(style.overflow, Overflow::ScrollY | Overflow::ScrollBoth)
            && let Some(n) = self.node(id)
        {
            let content_h = n.scroll_content_size.height;
            let view_h = rect.height();
            if content_h > view_h + 1.0 {
                let max_scroll = (content_h - view_h).max(1.0);
                let scroll_y = n.scroll_offset.y.clamp(0.0, max_scroll);
                let shadow_tint = match self.preferences.color_scheme {
                    ColorScheme::Dark => Color::BLACK.with_alpha(0.32),
                    ColorScheme::Light => Color::BLACK.with_alpha(0.14),
                };
                if scroll_y > 1.0 {
                    list.push(RenderCmd::Quad(Quad {
                        bounds: Rect::new(rect.left(), rect.top(), rect.width(), 12.0),
                        corners: Corners::ZERO,
                        fill: Brush::LinearGradient {
                            start: Point::new(rect.left(), rect.top()),
                            end: Point::new(rect.left(), rect.top() + 12.0),
                            color_start: shadow_tint,
                            color_end: Color::TRANSPARENT,
                        },
                        border_color: Color::TRANSPARENT,
                        border_width: 0.0,
                    }));
                }
                if scroll_y < max_scroll - 1.0 {
                    list.push(RenderCmd::Quad(Quad {
                        bounds: Rect::new(rect.left(), rect.bottom() - 12.0, rect.width(), 12.0),
                        corners: Corners::ZERO,
                        fill: Brush::LinearGradient {
                            start: Point::new(rect.left(), rect.bottom() - 12.0),
                            end: Point::new(rect.left(), rect.bottom()),
                            color_start: Color::TRANSPARENT,
                            color_end: shadow_tint,
                        },
                        border_color: Color::TRANSPARENT,
                        border_width: 0.0,
                    }));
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
                list.push(RenderCmd::Quad(Quad {
                    bounds: Rect::new(rect.right() - thumb_w - 3.0, thumb_y, thumb_w, thumb_h),
                    corners: Corners::all(thumb_w * 0.5),
                    fill: Brush::Solid(thumb_color),
                    border_color: Color::TRANSPARENT,
                    border_width: 0.0,
                }));
            }
        }

        if clips {
            list.push(RenderCmd::PopClip);
        }
        if pushed_opacity {
            list.push(RenderCmd::PopOpacity);
        }
        if pushed_transform {
            list.push(RenderCmd::PopTransform);
        }
    }
}
