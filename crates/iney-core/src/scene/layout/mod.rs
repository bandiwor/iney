//! Single-pass layout engine (`Flex`, `Grid`, `Stack`, `ContainerQuery`, `VirtualList`, overlays).

mod flex;
mod grid;
mod overlay;
mod virtual_list;

use iney_math::{Point, Rect, Size};
use iney_platform::PointerKind;
use iney_text::TextEngine;

use super::{DirtyFlags, NodeContent, Scene};
use crate::style::{Align, DisplayMode, Justify, Length, Overflow, OverlayKind};
use crate::{BoxConstraints, NodeId};

#[inline]
pub(super) fn push_unique_overlay(overlays: &mut Vec<NodeId>, id: NodeId) {
    if !overlays.contains(&id) {
        overlays.push(id);
    }
}

impl Scene {
    /// Runs layout over the scene graph and top-layer overlays, skipping the entire tree walk
    /// when only paint-stage properties (hover color, opacity, transform) changed.
    pub fn layout(&mut self, text_engine: &mut TextEngine) {
        for _ in 0..2 {
            self.apply_patches();
            if !self.layout_dirty {
                return;
            }
            let Some(root) = self.root else {
                return;
            };
            self.layout_dirty = false;
            let root_constraints = BoxConstraints::tight(self.viewport);
            let mut root_overlays = Vec::new();
            let size = self.layout_node(root, root_constraints, text_engine, &mut root_overlays);
            self.position_node(root, Point::ZERO, size);

            // Layout and position top-layer overlays (ModalDialog / Anchor-Positioned Popover)
            // plus any nested overlays (e.g. context submenus) in exact paint order.
            let mut displayed = std::mem::take(&mut self.displayed_overlays);
            displayed.clear();
            for overlay_id in root_overlays {
                self.layout_overlay(overlay_id, text_engine, &mut displayed);
            }
            self.displayed_overlays = displayed;
            if self.patches.is_empty() {
                break;
            }
        }
    }

    fn resolve_length(len: Length, available: f32) -> Option<f32> {
        match len {
            Length::Px(px) => Some(px),
            Length::Percent(p) if available.is_finite() => Some(available * p),
            Length::Fill if available.is_finite() => Some(available),
            Length::Auto | Length::Percent(_) | Length::Fill => None,
        }
    }

    pub(super) fn layout_node(
        &mut self,
        id: NodeId,
        constraints: BoxConstraints,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        self.layout_node_impl(id, constraints, false, false, text_engine, overlays)
    }

    pub(super) fn layout_node_impl(
        &mut self,
        id: NodeId,
        constraints: BoxConstraints,
        intrinsic_w: bool,
        intrinsic_h: bool,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let Some((visible, overlay_kind, container_query)) = self.node(id).map(|n| {
            (
                n.is_visible(),
                n.style.overlay(),
                n.rare.as_deref().and_then(|r| r.container_query.clone()),
            )
        }) else {
            return Size::ZERO;
        };
        if !visible {
            self.set_node_rect(id, Rect::ZERO);
            return Size::ZERO;
        }

        // Top-layer overlays do not consume layout space inside their parent flow;
        // they are laid out in viewport space right after the base tree finishes.
        if !matches!(overlay_kind, OverlayKind::None) {
            push_unique_overlay(overlays, id);
            return Size::ZERO;
        }

        // Container-query evaluation: adapt node style based on incoming inline constraint width.
        if let Some(cq) = container_query
            && constraints.max.width.is_finite()
            && let Some(n) = self.node_mut(id)
        {
            cq(constraints.max.width, &mut n.style);
        }

        let (style, children, is_text, is_rich_text, is_input, is_virtual) = {
            let Some(n) = self.node(id) else {
                return Size::ZERO;
            };
            (
                n.style.clone(),
                n.children.clone(),
                matches!(n.content, NodeContent::Text(_)),
                matches!(n.content, NodeContent::RichText(_)),
                matches!(n.content, NodeContent::TextInput(_)),
                matches!(n.content, NodeContent::VirtualList(_)),
            )
        };

        if style.display == DisplayMode::None {
            self.set_node_rect(id, Rect::ZERO);
            return Size::ZERO;
        }

        // Enforce WCAG 2.5.8 / 2.5.5 pointer-aware minimum target size on interactive controls,
        // without artificially bloating slim separators/split handles or selectable text spans.
        let min_target = if !is_text
            && !is_rich_text
            && self.node(id).is_some_and(|n| {
                n.semantics.role != crate::Role::Separator
                    && (n.has_click() || n.semantics.focusable())
            }) {
            match self.preferences.pointer_kind {
                PointerKind::Fine => 24.0_f32,
                PointerKind::Coarse => 44.0_f32,
            }
        } else {
            0.0
        };

        let explicit_w = if intrinsic_w && matches!(style.width, Length::Fill | Length::Percent(_))
        {
            None
        } else {
            Self::resolve_length(style.width, constraints.max.width)
        };
        let explicit_h = if intrinsic_h && matches!(style.height, Length::Fill | Length::Percent(_))
        {
            None
        } else {
            Self::resolve_length(style.height, constraints.max.height)
        };

        let min_w = style
            .min_width()
            .max(min_target)
            .max(constraints.min.width)
            .min(constraints.max.width);
        let min_h = style
            .min_height()
            .max(min_target)
            .max(constraints.min.height)
            .min(constraints.max.height);
        let max_w = explicit_w
            .unwrap_or(constraints.max.width)
            .min(style.max_width())
            .min(constraints.max.width)
            .max(min_w);
        let max_h = explicit_h
            .unwrap_or(constraints.max.height)
            .min(style.max_height())
            .min(constraints.max.height)
            .max(min_h);

        let pad_x = style.padding.horizontal_sum();
        let pad_y = style.padding.vertical_sum();
        let inner_max_w = (max_w - pad_x).max(0.0);
        let inner_max_h = (max_h - pad_y).max(0.0);
        let child_max_w = if matches!(style.overflow, Overflow::ScrollX | Overflow::ScrollBoth) {
            f32::INFINITY
        } else {
            inner_max_w
        };
        let child_max_h = if matches!(style.overflow, Overflow::ScrollY | Overflow::ScrollBoth) {
            f32::INFINITY
        } else {
            inner_max_h
        };

        let w_definite = explicit_w.is_some()
            || ((constraints.min.width - constraints.max.width).abs() < 0.5
                && constraints.max.width.is_finite());
        let h_definite = explicit_h.is_some()
            || ((constraints.min.height - constraints.max.height).abs() < 0.5
                && constraints.max.height.is_finite());

        let content_size = if is_text {
            self.measure_text_node(id, inner_max_w, text_engine)
        } else if is_rich_text {
            self.measure_rich_text_node(id, inner_max_w, text_engine)
        } else if is_input {
            self.measure_text_input_node(id, inner_max_w, text_engine)
        } else if is_virtual {
            let w = if inner_max_w.is_finite() {
                inner_max_w
            } else {
                400.0
            };
            let h = if inner_max_h.is_finite() {
                inner_max_h
            } else {
                400.0
            };
            Size::new(w, h)
        } else {
            match style.display {
                DisplayMode::FlexRow => {
                    if style.flex_wrap() && child_max_w.is_finite() {
                        self.layout_flex_row_wrap(
                            &children,
                            style.gap,
                            Size::new(child_max_w, child_max_h),
                            text_engine,
                            overlays,
                        )
                    } else {
                        self.layout_flex(
                            &children,
                            true,
                            w_definite
                                && !matches!(
                                    style.overflow,
                                    Overflow::ScrollX | Overflow::ScrollBoth
                                ),
                            h_definite
                                && !matches!(
                                    style.overflow,
                                    Overflow::ScrollY | Overflow::ScrollBoth
                                ),
                            (min_h - pad_y).max(0.0),
                            style.gap,
                            style.align,
                            Size::new(child_max_w, child_max_h),
                            text_engine,
                            overlays,
                        )
                    }
                }
                DisplayMode::FlexColumn => self.layout_flex(
                    &children,
                    false,
                    h_definite
                        && !matches!(style.overflow, Overflow::ScrollY | Overflow::ScrollBoth),
                    w_definite
                        && !matches!(style.overflow, Overflow::ScrollX | Overflow::ScrollBoth),
                    (min_w - pad_x).max(0.0),
                    style.gap,
                    style.align,
                    Size::new(child_max_w, child_max_h),
                    text_engine,
                    overlays,
                ),
                DisplayMode::Grid => self.layout_grid(
                    &children,
                    style.grid_columns(),
                    style.grid_auto_fit_min(),
                    style.gap,
                    Size::new(child_max_w, child_max_h),
                    text_engine,
                    overlays,
                ),
                DisplayMode::Stack => self.layout_stack(
                    &children,
                    Size::new(child_max_w, child_max_h),
                    text_engine,
                    overlays,
                ),
                DisplayMode::None => Size::ZERO,
            }
        };

        let out_w = explicit_w
            .unwrap_or(content_size.width + pad_x)
            .clamp(min_w, max_w);
        let out_h = explicit_h
            .unwrap_or(content_size.height + pad_y)
            .clamp(min_h, max_h);

        let final_size = constraints.constrain(Size::new(out_w, out_h));
        let prev_size = self.rect_unchecked(id).size;
        self.set_node_size(id, final_size);
        let is_scrollable = matches!(
            style.overflow,
            Overflow::ScrollY | Overflow::ScrollX | Overflow::ScrollBoth
        );
        let layout_size_cb = self
            .node(id)
            .and_then(|n| n.rare.as_deref())
            .and_then(|r| r.on_layout_size.clone());
        if let Some(n) = self.node_mut(id) {
            if is_scrollable {
                let sc = n.scroll_mut();
                sc.content_size =
                    Size::new(content_size.width + pad_x, content_size.height + pad_y);
                let max_x = (sc.content_size.width - final_size.width).max(0.0);
                let max_y = (sc.content_size.height - final_size.height).max(0.0);
                sc.offset.x = sc.offset.x.clamp(0.0, max_x);
                sc.offset.y = sc.offset.y.clamp(0.0, max_y);
            }
            n.dirty = DirtyFlags::NONE;
        }
        if let Some(cb) = layout_size_cb
            && ((prev_size.width - final_size.width).abs() > 0.25
                || (prev_size.height - final_size.height).abs() > 0.25)
        {
            self.run_in_node_scope(id, || cb(final_size));
        }

        // Materialize ONLY the visible items of a VirtualList once its viewport height is known!
        if is_virtual {
            self.materialize_virtual_list(id, final_size, text_engine, overlays);
        }

        final_size
    }

    fn measure_text_node(
        &mut self,
        id: NodeId,
        max_width: f32,
        text_engine: &mut TextEngine,
    ) -> Size {
        let scale = self.scale_factor;
        let text_scale = self.preferences.text_scale;
        let Some(n) = self.node_mut(id) else {
            return Size::ZERO;
        };
        let NodeContent::Text(data) = &mut n.content else {
            return Size::ZERO;
        };

        let needs_reshape = data.cached.as_ref().is_none_or(|c| {
            if (c.scale_factor - scale).abs() > 1e-3 {
                return true;
            }
            if (data.cached_width - max_width).abs() <= 0.5
                || data.style.wrap == iney_text::TextWrap::NoWrap
            {
                return false;
            }
            !(data.style.align == iney_text::TextAlign::Start
                && c.layout.len() <= 1
                && c.logical_size.width + 0.5 <= max_width
                && (data.style.wrap != iney_text::TextWrap::Ellipsis
                    || c.logical_size.width + 0.5 <= data.cached_width))
        });
        if needs_reshape {
            let mut effective = data.style.clone();
            effective.size *= text_scale;
            let opt_max = if max_width.is_finite() {
                Some(max_width)
            } else {
                None
            };
            let shaped = text_engine.shape(&data.text, &effective, opt_max, scale);
            let sz = shaped.logical_size;
            data.cached = Some(shaped);
            data.cached_width = max_width;
            sz
        } else {
            data.cached.as_ref().map_or(Size::ZERO, |c| c.logical_size)
        }
    }

    fn measure_rich_text_node(
        &mut self,
        id: NodeId,
        max_width: f32,
        text_engine: &mut TextEngine,
    ) -> Size {
        let scale = self.scale_factor;
        let text_scale = self.preferences.text_scale;
        let Some(n) = self.node_mut(id) else {
            return Size::ZERO;
        };
        let NodeContent::RichText(data) = &mut n.content else {
            return Size::ZERO;
        };

        let needs_reshape = data.cached.as_ref().is_none_or(|c| {
            if (c.scale_factor - scale).abs() > 1e-3 {
                return true;
            }
            if (data.cached_width - max_width).abs() <= 0.5
                || data.style.wrap == iney_text::TextWrap::NoWrap
            {
                return false;
            }
            !(data.style.align == iney_text::TextAlign::Start
                && c.layout.len() <= 1
                && c.logical_size.width + 0.5 <= max_width
                && (data.style.wrap != iney_text::TextWrap::Ellipsis
                    || c.logical_size.width + 0.5 <= data.cached_width))
        });
        if needs_reshape {
            let mut effective = data.style.clone();
            effective.size *= text_scale;
            let opt_max = if max_width.is_finite() {
                Some(max_width)
            } else {
                None
            };
            let shaped =
                text_engine.shape_rich(&data.rich, &effective, &data.palette, opt_max, scale);
            let sz = shaped.logical_size;
            data.cached = Some(shaped);
            data.cached_width = max_width;
            sz
        } else {
            data.cached.as_ref().map_or(Size::ZERO, |c| c.logical_size)
        }
    }

    fn measure_text_input_node(
        &mut self,
        id: NodeId,
        max_width: f32,
        text_engine: &mut TextEngine,
    ) -> Size {
        let scale = self.scale_factor;
        let text_scale = self.preferences.text_scale;
        let Some(n) = self.node_mut(id) else {
            return Size::ZERO;
        };
        let NodeContent::TextInput(data) = &mut n.content else {
            return Size::ZERO;
        };

        let min_h = if data.style.trim_vertical_box && !data.editor.multiline {
            data.style.size * text_scale * 0.72
        } else {
            data.style.size * text_scale * data.style.line_height
        };
        let needs_reshape = data.cached.is_none()
            || (data.editor.multiline && (data.cached_width - max_width).abs() > 0.5)
            || data
                .cached
                .as_ref()
                .is_some_and(|c| (c.scale_factor - scale).abs() > 1e-3);
        if needs_reshape {
            let display = data.editor.display_text_cow();
            let mut effective = data.style.clone();
            effective.size *= text_scale;
            let (content, color) = if display.is_empty() {
                (data.placeholder.as_str(), data.placeholder_color)
            } else {
                (display.as_ref(), effective.color)
            };
            effective.color = color;
            let opt_max = if max_width.is_finite() && data.editor.multiline {
                Some(max_width)
            } else {
                None
            };
            let shaped = text_engine.shape(content, &effective, opt_max, scale);
            let sz = Size::new(
                shaped.logical_size.width.max(120.0),
                shaped.logical_size.height.max(min_h),
            );
            data.cached = Some(shaped);
            data.cached_width = max_width;
            sz
        } else {
            data.cached.as_ref().map_or(Size::new(120.0, min_h), |c| {
                Size::new(
                    c.logical_size.width.max(120.0),
                    c.logical_size.height.max(min_h),
                )
            })
        }
    }

    fn layout_stack(
        &mut self,
        children: &[NodeId],
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let mut max_w = 0.0_f32;
        let mut max_h = 0.0_f32;
        for &cid in children {
            let sz = self.layout_node(cid, BoxConstraints::loose(inner_max), text_engine, overlays);
            max_w = max_w.max(sz.width);
            max_h = max_h.max(sz.height);
        }
        Size::new(max_w, max_h)
    }

    pub(super) fn position_node(&mut self, id: NodeId, origin: Point, size: Size) {
        self.set_node_rect(id, Rect::from_origin_size(origin, size));
        // Clamp scroll offsets against final positioned viewport size on both axes BEFORE
        // computing `content_origin` so shrinking content or resizing never leaves a blank view.
        if let Some(n) = self.node_mut(id)
            && matches!(
                n.style.overflow,
                Overflow::ScrollY | Overflow::ScrollX | Overflow::ScrollBoth
            )
        {
            let sc = n.scroll_mut();
            let max_x = (sc.content_size.width - size.width).max(0.0);
            let max_y = (sc.content_size.height - size.height).max(0.0);
            sc.offset.x = sc.offset.x.clamp(0.0, max_x);
            sc.offset.y = sc.offset.y.clamp(0.0, max_y);
        }
        let Some((style, children, scroll_offset, is_virtual)) = self.node(id).map(|n| {
            (
                n.style.clone(),
                n.children.clone(),
                n.scroll_offset(),
                matches!(n.content, NodeContent::VirtualList(_)),
            )
        }) else {
            return;
        };

        if is_virtual {
            self.position_virtual_list(id, origin, style.padding);
            return;
        }

        let content_origin = Point::new(
            origin.x + style.padding.left - scroll_offset.x,
            origin.y + style.padding.top - scroll_offset.y,
        );
        let inner_w = (size.width - style.padding.horizontal_sum()).max(0.0);
        let inner_h = (size.height - style.padding.vertical_sum()).max(0.0);

        let flow_children: Vec<NodeId> = children
            .into_iter()
            .filter(|&cid| {
                self.node(cid).is_some_and(|c| {
                    c.is_displayed() && matches!(c.style.overlay(), OverlayKind::None)
                })
            })
            .collect();

        let place_children = |scene: &mut Self, content_origin: Point| match style.display {
            DisplayMode::FlexRow if style.flex_wrap() => {
                scene.position_flex_row_wrap(&flow_children, &style, content_origin, inner_w);
            }
            DisplayMode::FlexRow | DisplayMode::FlexColumn => {
                scene.position_flex(&flow_children, &style, content_origin, inner_w, inner_h);
            }
            DisplayMode::Grid => {
                scene.position_grid(&flow_children, &style, content_origin, inner_w);
            }
            DisplayMode::Stack => {
                for &cid in &flow_children {
                    let csize = scene.rect_unchecked(cid).size;
                    let cx = match style.align {
                        Align::Start | Align::Stretch => 0.0,
                        Align::Center => (inner_w - csize.width).max(0.0) * 0.5,
                        Align::End => (inner_w - csize.width).max(0.0),
                    };
                    let cy = match style.justify {
                        Justify::Start | Justify::SpaceBetween => 0.0,
                        Justify::Center => (inner_h - csize.height).max(0.0) * 0.5,
                        Justify::End => (inner_h - csize.height).max(0.0),
                    };
                    scene.position_node(
                        cid,
                        Point::new(content_origin.x + cx, content_origin.y + cy),
                        csize,
                    );
                }
            }
            DisplayMode::None => {}
        };

        place_children(self, content_origin);

        // Apply any pending `ScrollChildIntoView` minimally once exact child rects are known.
        let pending_child = self.node_mut(id).and_then(|n| {
            n.rare
                .as_deref_mut()
                .and_then(|r| r.scroll.as_mut())
                .and_then(crate::scene::content::ScrollState::take_pending_scroll_child)
        });
        if let Some(child_idx) = pending_child
            && matches!(style.overflow, Overflow::ScrollY | Overflow::ScrollBoth)
            && let Some(&target_cid) = flow_children.get(child_idx)
        {
            let target_rect = self.rect_unchecked(target_cid);
            let view_top = origin.y + style.padding.top;
            let view_bottom = origin.y + size.height - style.padding.bottom;
            let mut next_offset_y = scroll_offset.y;
            if target_rect.top() < view_top {
                next_offset_y -= view_top - target_rect.top();
            } else if target_rect.bottom() > view_bottom {
                next_offset_y += target_rect.bottom() - view_bottom;
            }
            let max_y = self.node(id).map_or(0.0, |n| {
                (n.scroll_content_size().height - size.height).max(0.0)
            });
            next_offset_y = next_offset_y.clamp(0.0, max_y);
            if (next_offset_y - scroll_offset.y).abs() > 0.25 {
                if let Some(n) = self.node_mut(id) {
                    n.scroll_mut().offset.y = next_offset_y;
                }
                let updated_origin = Point::new(
                    origin.x + style.padding.left - scroll_offset.x,
                    origin.y + style.padding.top - next_offset_y,
                );
                place_children(self, updated_origin);
            }
        }
    }
}
