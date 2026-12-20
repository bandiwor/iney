//! Single-pass layout engine (`Flex`, `Grid`, `Stack`, `ContainerQuery`, `VirtualList`, overlays).

use std::rc::Rc;

use iney_math::{Edges, Point, Rect, Size};
use iney_platform::PointerKind;
use iney_text::TextEngine;

use super::{DirtyFlags, NodeContent, Scene};
use crate::style::{
    Align, AnchorPlacement, DisplayMode, GridTrack, Justify, Length, Overflow, OverlayKind,
};
use crate::{BoxConstraints, NodeId};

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
            let mut overlays = Vec::new();
            let size = self.layout_node(root, root_constraints, text_engine, &mut overlays);
            self.position_node(root, Point::ZERO, size);

            // Layout and position top-layer overlays (ModalDialog / Anchor-Positioned Popover) in viewport space.
            for overlay_id in overlays {
                self.layout_overlay(overlay_id, text_engine);
            }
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

    fn layout_node(
        &mut self,
        id: NodeId,
        constraints: BoxConstraints,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        self.layout_node_impl(id, constraints, false, false, text_engine, overlays)
    }

    fn layout_node_impl(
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
            overlays.push(id);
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
            cb(final_size);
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

        let needs_reshape = data.cached.is_none()
            || (data.cached_width - max_width).abs() > 0.5
            || data
                .cached
                .as_ref()
                .is_some_and(|c| (c.scale_factor - scale).abs() > 1e-3);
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

        let needs_reshape = data.cached.is_none()
            || (data.cached_width - max_width).abs() > 0.5
            || data
                .cached
                .as_ref()
                .is_some_and(|c| (c.scale_factor - scale).abs() > 1e-3);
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

        let min_h = data.style.size * text_scale * data.style.line_height;
        let needs_reshape = data.cached.is_none()
            || (data.editor.multiline && (data.cached_width - max_width).abs() > 0.5)
            || data
                .cached
                .as_ref()
                .is_some_and(|c| (c.scale_factor - scale).abs() > 1e-3);
        if needs_reshape {
            let display = data.editor.display_text();
            let mut effective = data.style.clone();
            effective.size *= text_scale;
            let (content, color) = if display.is_empty() {
                (data.placeholder.as_str(), data.placeholder_color)
            } else {
                (display.as_str(), effective.color)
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

    #[allow(clippy::too_many_arguments)]
    fn layout_flex(
        &mut self,
        children: &[NodeId],
        is_row: bool,
        cross_definite: bool,
        min_cross_inner: f32,
        gap: f32,
        align: Align,
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let mut visible_children = Vec::with_capacity(children.len());
        let mut total_grow = 0.0_f32;
        for &cid in children {
            if let Some(c) = self.node(cid)
                && c.is_displayed()
            {
                if !matches!(c.style.overlay(), OverlayKind::None) {
                    overlays.push(cid);
                    continue;
                }
                total_grow += c.style.flex_grow.max(0.0);
                visible_children.push(cid);
            }
        }
        if visible_children.is_empty() {
            return Size::ZERO;
        }

        let total_gaps = gap * ((visible_children.len().saturating_sub(1)) as f32);
        let main_limit = if is_row {
            inner_max.width
        } else {
            inner_max.height
        };
        let cross_limit = if is_row {
            inner_max.height
        } else {
            inner_max.width
        };

        // Pass 1: measure non-growing children first so remaining space is distributed to `flex_grow`.
        // When `cross_definite == false` (shrink-to-fit container like a menu/popover), measure
        // `Length::Fill` children at their intrinsic cross size first so they don't expand the
        // container to full viewport width, then stretch them to the resolved width below.
        let mut used_main = total_gaps;
        let mut max_cross = 0.0_f32;
        let mut sizes = vec![Size::ZERO; visible_children.len()];
        let mut needs_cross_stretch: Vec<usize> = Vec::new();

        for (i, &cid) in visible_children.iter().enumerate() {
            let (grow, margin, child_fills_cross) =
                self.node(cid).map_or((0.0, Edges::ZERO, false), |c| {
                    let cross_len = if is_row {
                        c.style.height
                    } else {
                        c.style.width
                    };
                    (
                        c.style.flex_grow,
                        c.style.margin(),
                        matches!(cross_len, Length::Fill | Length::Percent(_)),
                    )
                });
            if grow > 0.0 {
                continue;
            }
            let intrinsic_cross = !cross_definite && child_fills_cross;
            if intrinsic_cross {
                needs_cross_stretch.push(i);
            }
            let child_constraints = if is_row {
                BoxConstraints {
                    min: Size::new(
                        0.0,
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.vertical_sum()).max(0.0)
                        } else {
                            0.0
                        },
                    ),
                    max: Size::new(
                        (main_limit - used_main - margin.horizontal_sum()).max(0.0),
                        (cross_limit - margin.vertical_sum()).max(0.0),
                    ),
                }
            } else {
                BoxConstraints {
                    min: Size::new(
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.horizontal_sum()).max(0.0)
                        } else {
                            0.0
                        },
                        0.0,
                    ),
                    max: Size::new(
                        (cross_limit - margin.horizontal_sum()).max(0.0),
                        if main_limit.is_finite() {
                            (main_limit - used_main - margin.vertical_sum()).max(0.0)
                        } else {
                            f32::INFINITY
                        },
                    ),
                }
            };
            let sz = self.layout_node_impl(
                cid,
                child_constraints,
                !is_row && intrinsic_cross,
                is_row && intrinsic_cross,
                text_engine,
                overlays,
            );
            sizes[i] = sz;
            if is_row {
                used_main += sz.width + margin.horizontal_sum();
                max_cross = max_cross.max(sz.height + margin.vertical_sum());
            } else {
                used_main += sz.height + margin.vertical_sum();
                max_cross = max_cross.max(sz.width + margin.horizontal_sum());
            }
        }

        // Pass 1.5: in shrink-to-fit containers (`!cross_definite`), stretch `Length::Fill` children
        // to the container's true resolved cross size (e.g. menu items filling the compact menu box).
        if !needs_cross_stretch.is_empty() {
            let resolved_cross = max_cross.max(min_cross_inner).min(cross_limit);
            for idx in needs_cross_stretch {
                let cid = visible_children[idx];
                let margin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin());
                let prev = sizes[idx];
                let child_constraints = if is_row {
                    let h = (resolved_cross - margin.vertical_sum()).max(0.0);
                    BoxConstraints {
                        min: Size::new(prev.width, h),
                        max: Size::new(prev.width, h),
                    }
                } else {
                    let w = (resolved_cross - margin.horizontal_sum()).max(0.0);
                    BoxConstraints {
                        min: Size::new(w, 0.0),
                        max: Size::new(w, f32::INFINITY),
                    }
                };
                let sz = self.layout_node(cid, child_constraints, text_engine, overlays);
                if is_row {
                    used_main += sz.width - prev.width;
                    max_cross = max_cross.max(sz.height + margin.vertical_sum());
                } else {
                    used_main += sz.height - prev.height;
                    max_cross = max_cross.max(sz.width + margin.horizontal_sum());
                }
                sizes[idx] = sz;
            }
        }

        // Pass 2: distribute remaining main-axis space to `flex_grow` children.
        if total_grow > 0.0 {
            let remaining = if main_limit.is_finite() {
                (main_limit - used_main).max(0.0)
            } else {
                0.0
            };
            for (i, &cid) in visible_children.iter().enumerate() {
                let grow = self.node(cid).map_or(0.0, |c| c.style.flex_grow);
                if grow <= 0.0 {
                    continue;
                }
                let (margin, c_max_w, c_max_h) = self
                    .node(cid)
                    .map_or((Edges::ZERO, f32::INFINITY, f32::INFINITY), |c| {
                        (c.style.margin(), c.style.max_width(), c.style.max_height())
                    });
                let share = remaining * (grow / total_grow);
                let child_constraints = if is_row {
                    let w = (share - margin.horizontal_sum()).max(0.0).min(c_max_w);
                    let h_min =
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.vertical_sum()).max(0.0)
                        } else {
                            0.0
                        };
                    BoxConstraints {
                        min: Size::new(w, h_min),
                        max: Size::new(w, (cross_limit - margin.vertical_sum()).max(0.0)),
                    }
                } else {
                    let h = (share - margin.vertical_sum()).max(0.0).min(c_max_h);
                    let w_min =
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.horizontal_sum()).max(0.0)
                        } else {
                            0.0
                        };
                    BoxConstraints {
                        min: Size::new(w_min, h),
                        max: Size::new((cross_limit - margin.horizontal_sum()).max(0.0), h),
                    }
                };
                let sz = self.layout_node(cid, child_constraints, text_engine, overlays);
                sizes[i] = sz;
                if is_row {
                    used_main += sz.width + margin.horizontal_sum();
                    max_cross = max_cross.max(sz.height + margin.vertical_sum());
                } else {
                    used_main += sz.height + margin.vertical_sum();
                    max_cross = max_cross.max(sz.width + margin.horizontal_sum());
                }
            }
        }

        if is_row {
            Size::new(used_main, max_cross)
        } else {
            Size::new(max_cross, used_main)
        }
    }

    fn layout_flex_row_wrap(
        &mut self,
        children: &[NodeId],
        gap: f32,
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let mut cursor_x = 0.0_f32;
        let mut line_h = 0.0_f32;
        let mut total_h = 0.0_f32;
        let mut max_w = 0.0_f32;

        for &cid in children {
            let Some((vis, disp, overlay, margin)) = self.node(cid).map(|c| {
                (
                    c.is_visible(),
                    c.style.display,
                    c.style.overlay(),
                    c.style.margin(),
                )
            }) else {
                continue;
            };
            if !vis || disp == DisplayMode::None {
                continue;
            }
            if !matches!(overlay, OverlayKind::None) {
                overlays.push(cid);
                continue;
            }
            let sz = self.layout_node(
                cid,
                BoxConstraints {
                    min: Size::ZERO,
                    max: Size::new(
                        (inner_max.width - margin.horizontal_sum()).max(0.0),
                        (inner_max.height - margin.vertical_sum()).max(0.0),
                    ),
                },
                text_engine,
                overlays,
            );
            let item_w = sz.width + margin.horizontal_sum();
            let item_h = sz.height + margin.vertical_sum();
            if cursor_x > 0.0 && cursor_x + gap + item_w > inner_max.width + 0.5 {
                max_w = max_w.max(cursor_x);
                total_h += line_h + gap;
                cursor_x = item_w;
                line_h = item_h;
            } else {
                if cursor_x > 0.0 {
                    cursor_x += gap;
                }
                cursor_x += item_w;
                line_h = line_h.max(item_h);
            }
        }
        max_w = max_w.max(cursor_x);
        total_h += line_h;
        Size::new(max_w, total_h)
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_grid(
        &mut self,
        children: &[NodeId],
        columns: &[GridTrack],
        auto_fit_min: f32,
        gap: f32,
        inner_max: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) -> Size {
        let avail_w = if inner_max.width.is_finite() {
            inner_max.width
        } else {
            800.0
        };
        let visible_count = children
            .iter()
            .filter(|&&cid| {
                self.node(cid).is_some_and(|c| {
                    c.is_visible()
                        && c.style.display != DisplayMode::None
                        && matches!(c.style.overlay(), OverlayKind::None)
                })
            })
            .count();
        let col_widths = resolve_grid_columns(columns, auto_fit_min, gap, avail_w, visible_count);
        let col_count = col_widths.len().max(1);

        let mut total_h = 0.0_f32;
        let mut row_h = 0.0_f32;
        let mut col_idx = 0_usize;

        for &cid in children {
            let Some(c) = self.node(cid) else { continue };
            if !c.is_visible() || c.style.display == DisplayMode::None {
                continue;
            }
            if !matches!(c.style.overlay(), OverlayKind::None) {
                overlays.push(cid);
                continue;
            }
            let cw = col_widths[col_idx];
            let sz = self.layout_node(
                cid,
                BoxConstraints {
                    min: Size::new(cw, 0.0),
                    max: Size::new(cw, f32::INFINITY),
                },
                text_engine,
                overlays,
            );
            row_h = row_h.max(sz.height);
            col_idx += 1;
            if col_idx == col_count {
                total_h += row_h + gap;
                row_h = 0.0;
                col_idx = 0;
            }
        }
        if col_idx > 0 {
            total_h += row_h;
        } else if total_h > 0.0 {
            total_h -= gap;
        }
        Size::new(avail_w, total_h)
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

    fn materialize_virtual_list(
        &mut self,
        id: NodeId,
        viewport_size: Size,
        text_engine: &mut TextEngine,
        overlays: &mut Vec<NodeId>,
    ) {
        let (builder, pad) = {
            let Some(n) = self.node(id) else {
                return;
            };
            let pad = n.style.padding;
            let NodeContent::VirtualList(vl) = &n.content else {
                return;
            };
            (Rc::clone(&vl.builder), pad)
        };

        let vh = (viewport_size.height - pad.vertical_sum()).max(1.0);
        let inner_w = (viewport_size.width - pad.horizontal_sum()).max(1.0);

        // Converge visible window across measured heights (handles short rows vs large estimates
        // on the very first frame without leaving blank space at the bottom!).
        let mut settled_positions = Vec::new();
        for pass in 0..64_usize {
            let positions = {
                let Some(n) = self.node_mut(id) else {
                    return;
                };
                let NodeContent::VirtualList(vl) = &mut n.content else {
                    return;
                };
                vl.state.layout_window(vh)
            };

            let mut newly_mounted = 0_usize;
            let mut height_changed = false;

            for &(idx, _) in &positions {
                let existing = self.node(id).and_then(|n| {
                    if let NodeContent::VirtualList(vl) = &n.content {
                        vl.visible_slots.get(&idx).copied()
                    } else {
                        None
                    }
                });
                let (cid, is_new) = if let Some(cid) = existing {
                    (cid, false)
                } else {
                    // Scope BOTH `builder(idx)` and `mount(self)` so off-screen eviction disposes
                    // all signals, effects, and animations created for this virtual row!
                    let (row_scope, cid) = iney_reactive::create_scope(|_| {
                        let view = builder(idx);
                        view.mount(self)
                    });
                    if let Some(c) = self.node_mut(cid) {
                        c.parent = Some(id);
                        c.rare_mut().scope = Some(row_scope);
                    }
                    if let Some(n) = self.node_mut(id)
                        && let NodeContent::VirtualList(vl) = &mut n.content
                    {
                        vl.visible_slots.insert(idx, cid);
                    }
                    newly_mounted += 1;
                    (cid, true)
                };

                if is_new || pass == 0 {
                    let sz = self.layout_node(
                        cid,
                        BoxConstraints {
                            min: Size::new(inner_w, 0.0),
                            max: Size::new(inner_w, f32::INFINITY),
                        },
                        text_engine,
                        overlays,
                    );
                    if let Some(n) = self.node_mut(id)
                        && let NodeContent::VirtualList(vl) = &mut n.content
                    {
                        let prev_h = vl.state.item_height(idx);
                        vl.state.record_measured_height(idx, sz.height);
                        if (prev_h - sz.height).abs() > 0.5 {
                            height_changed = true;
                        }
                    }
                }
            }

            settled_positions = positions;
            if newly_mounted == 0 && !height_changed {
                break;
            }
        }

        let needed: Vec<usize> = settled_positions.iter().map(|&(i, _)| i).collect();

        // Recycle ALL items outside the settled visible + overscan window (including Pass-1 extras).
        let current_keys: Vec<usize> = self
            .node(id)
            .map(|n| {
                if let NodeContent::VirtualList(vl) = &n.content {
                    vl.visible_slots.keys().copied().collect()
                } else {
                    Vec::new()
                }
            })
            .unwrap_or_default();
        let mut to_remove = Vec::new();
        for key in current_keys {
            if !needed.contains(&key)
                && let Some(n) = self.node_mut(id)
                && let NodeContent::VirtualList(vl) = &mut n.content
                && let Some(cid) = vl.visible_slots.remove(&key)
            {
                to_remove.push(cid);
            }
        }
        for cid in to_remove {
            self.remove_subtree(cid);
        }

        if let Some(n) = self.node_mut(id)
            && let NodeContent::VirtualList(vl) = &mut n.content
        {
            vl.last_positions = settled_positions;
        }
    }

    fn position_node(&mut self, id: NodeId, origin: Point, size: Size) {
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

        let content_origin = Point::new(
            origin.x + style.padding.left - scroll_offset.x,
            origin.y + style.padding.top - scroll_offset.y,
        );
        let inner_w = (size.width - style.padding.horizontal_sum()).max(0.0);
        let inner_h = (size.height - style.padding.vertical_sum()).max(0.0);

        if is_virtual {
            let placed: Vec<(NodeId, f32)> = {
                let Some(n) = self.node(id) else { return };
                let NodeContent::VirtualList(vl) = &n.content else {
                    return;
                };
                vl.last_positions
                    .iter()
                    .filter_map(|&(idx, y)| vl.visible_slots.get(&idx).map(|&cid| (cid, y)))
                    .collect()
            };
            for (cid, y) in placed {
                let csize = self.rect_unchecked(cid).size;
                let item_origin = Point::new(
                    origin.x + style.padding.left,
                    origin.y + style.padding.top + y,
                );
                self.position_node(cid, item_origin, csize);
            }
            return;
        }

        let flow_children: Vec<NodeId> = children
            .into_iter()
            .filter(|&cid| {
                self.node(cid).is_some_and(|c| {
                    c.is_displayed() && matches!(c.style.overlay(), OverlayKind::None)
                })
            })
            .collect();

        match style.display {
            DisplayMode::FlexRow if style.flex_wrap() => {
                // Partition children into wrapped lines (flat storage, zero nested Vecs) so each
                // line honors both `justify` and `align`.
                let mut items: Vec<(NodeId, Size, Edges)> = Vec::with_capacity(flow_children.len());
                let mut lines: Vec<(usize, usize, f32, f32)> = Vec::new();
                let mut line_start = 0_usize;
                let mut cur_w = 0.0_f32;
                let mut cur_h = 0.0_f32;

                for cid in flow_children {
                    let csize = self.rect_unchecked(cid).size;
                    let cmargin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin());
                    let item_w = csize.width + cmargin.horizontal_sum();
                    let item_h = csize.height + cmargin.vertical_sum();
                    if items.len() > line_start && cur_w + style.gap + item_w > inner_w + 0.5 {
                        lines.push((line_start, items.len(), cur_w, cur_h));
                        line_start = items.len();
                        cur_w = item_w;
                        cur_h = item_h;
                    } else {
                        if items.len() > line_start {
                            cur_w += style.gap;
                        }
                        cur_w += item_w;
                        cur_h = cur_h.max(item_h);
                    }
                    items.push((cid, csize, cmargin));
                }
                if items.len() > line_start {
                    lines.push((line_start, items.len(), cur_w, cur_h));
                }

                let mut cursor_y = 0.0_f32;
                for (start, end, line_w, line_h) in lines {
                    let count = end - start;
                    let free = (inner_w - line_w).max(0.0);
                    let (mut cursor_x, between_gap) = match style.justify {
                        Justify::Center => (free * 0.5, style.gap),
                        Justify::End => (free, style.gap),
                        Justify::SpaceBetween if count > 1 => {
                            (0.0, style.gap + free / ((count - 1) as f32))
                        }
                        Justify::Start | Justify::SpaceBetween => (0.0, style.gap),
                    };
                    for &(cid, csize, cmargin) in &items[start..end] {
                        let cross_avail = (line_h - cmargin.vertical_sum()).max(0.0);
                        let cy = match style.align {
                            Align::Start | Align::Stretch => cmargin.top,
                            Align::Center => {
                                cmargin.top + (cross_avail - csize.height).max(0.0) * 0.5
                            }
                            Align::End => cmargin.top + (cross_avail - csize.height).max(0.0),
                        };
                        let pt = Point::new(
                            content_origin.x + cursor_x + cmargin.left,
                            content_origin.y + cursor_y + cy,
                        );
                        cursor_x += csize.width + cmargin.horizontal_sum() + between_gap;
                        self.position_node(cid, pt, csize);
                    }
                    cursor_y += line_h + style.gap;
                }
            }
            DisplayMode::FlexRow | DisplayMode::FlexColumn => {
                let is_row = style.display == DisplayMode::FlexRow;
                let total_gaps = style.gap * ((flow_children.len().saturating_sub(1)) as f32);
                let total_main: f32 = flow_children
                    .iter()
                    .map(|&cid| {
                        let crect = self.rect_unchecked(cid);
                        let cmargin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin());
                        if is_row {
                            crect.width() + cmargin.horizontal_sum()
                        } else {
                            crect.height() + cmargin.vertical_sum()
                        }
                    })
                    .sum::<f32>()
                    + total_gaps;

                let avail_main = if is_row { inner_w } else { inner_h };
                let free = (avail_main - total_main).max(0.0);
                let (mut main_cursor, between_gap) = match style.justify {
                    Justify::Center => (free * 0.5, style.gap),
                    Justify::End => (free, style.gap),
                    Justify::SpaceBetween if flow_children.len() > 1 => {
                        (0.0, style.gap + free / ((flow_children.len() - 1) as f32))
                    }
                    Justify::Start | Justify::SpaceBetween => (0.0, style.gap),
                };

                for cid in flow_children {
                    let csize = self.rect_unchecked(cid).size;
                    let cmargin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin());
                    let child_origin = if is_row {
                        let cross_avail = (inner_h - cmargin.vertical_sum()).max(0.0);
                        let cy = match style.align {
                            Align::Start | Align::Stretch => cmargin.top,
                            Align::Center => {
                                cmargin.top + (cross_avail - csize.height).max(0.0) * 0.5
                            }
                            Align::End => cmargin.top + (cross_avail - csize.height).max(0.0),
                        };
                        let pt = Point::new(
                            content_origin.x + main_cursor + cmargin.left,
                            content_origin.y + cy,
                        );
                        main_cursor += csize.width + cmargin.horizontal_sum() + between_gap;
                        pt
                    } else {
                        let cross_avail = (inner_w - cmargin.horizontal_sum()).max(0.0);
                        let cx = match style.align {
                            Align::Start | Align::Stretch => cmargin.left,
                            Align::Center => {
                                cmargin.left + (cross_avail - csize.width).max(0.0) * 0.5
                            }
                            Align::End => cmargin.left + (cross_avail - csize.width).max(0.0),
                        };
                        let pt = Point::new(
                            content_origin.x + cx,
                            content_origin.y + main_cursor + cmargin.top,
                        );
                        main_cursor += csize.height + cmargin.vertical_sum() + between_gap;
                        pt
                    };
                    self.position_node(cid, child_origin, csize);
                }
            }
            DisplayMode::Grid => {
                let col_widths = resolve_grid_columns(
                    style.grid_columns(),
                    style.grid_auto_fit_min(),
                    style.gap,
                    inner_w,
                    flow_children.len(),
                );
                let col_count = col_widths.len().max(1);
                let mut col_x = vec![0.0_f32; col_count];
                let mut acc = 0.0_f32;
                for i in 0..col_count {
                    col_x[i] = acc;
                    acc += col_widths[i] + style.gap;
                }
                let mut col_idx = 0_usize;
                let mut y = 0.0_f32;
                let mut row_h = 0.0_f32;
                for cid in flow_children {
                    let csize = self.rect_unchecked(cid).size;
                    let pt = Point::new(content_origin.x + col_x[col_idx], content_origin.y + y);
                    self.position_node(cid, pt, csize);
                    row_h = row_h.max(csize.height);
                    col_idx += 1;
                    if col_idx == col_count {
                        y += row_h + style.gap;
                        row_h = 0.0;
                        col_idx = 0;
                    }
                }
            }
            DisplayMode::Stack => {
                for cid in flow_children {
                    let csize = self.rect_unchecked(cid).size;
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
                    self.position_node(
                        cid,
                        Point::new(content_origin.x + cx, content_origin.y + cy),
                        csize,
                    );
                }
            }
            DisplayMode::None => {}
        }
    }

    /// Top-layer overlay layout: `ModalDialog` (centered) & Popover (anchor-positioned + auto-flip).
    fn layout_overlay(&mut self, id: NodeId, text_engine: &mut TextEngine) {
        let Some(overlay_kind) = self.node(id).map(|n| n.style.overlay()) else {
            return;
        };
        // Temporarily clear overlay flag while measuring its internal box.
        if let Some(n) = self.node_mut(id) {
            n.style.set_overlay(OverlayKind::None);
        }
        let mut nested = Vec::new();
        let max_size = Size::new(
            (self.viewport.width - 24.0).max(120.0),
            (self.viewport.height - 24.0).max(80.0),
        );
        let size = self.layout_node(
            id,
            BoxConstraints::loose(max_size),
            text_engine,
            &mut nested,
        );
        if let Some(n) = self.node_mut(id) {
            n.style.set_overlay(overlay_kind);
        }

        let origin = match overlay_kind {
            OverlayKind::ModalDialog { .. } => Point::new(
                ((self.viewport.width - size.width) * 0.5).max(12.0),
                ((self.viewport.height - size.height) * 0.5).max(12.0),
            ),
            OverlayKind::Popover {
                anchor,
                anchor_point,
                placement,
                offset,
                ..
            } => {
                let anchor_rect = if let Some(pt) = anchor_point {
                    Rect::new(pt.x, pt.y, 1.0, 1.0)
                } else if let Some(aid) = anchor
                    && self.node(aid).is_some()
                {
                    self.rect_unchecked(aid)
                } else {
                    Rect::new(
                        self.viewport.width * 0.5,
                        self.viewport.height * 0.5,
                        1.0,
                        1.0,
                    )
                };
                compute_anchor_position(anchor_rect, size, placement, offset, self.viewport)
            }
            OverlayKind::None => Point::ZERO,
        };

        self.position_node(id, origin, size);
        for nested_id in nested {
            self.layout_overlay(nested_id, text_engine);
        }
    }

    // =========================================================================
}

fn resolve_grid_columns(
    tracks: &[GridTrack],
    auto_fit_min: f32,
    gap: f32,
    avail_width: f32,
    item_count: usize,
) -> Vec<f32> {
    if auto_fit_min > 0.0 {
        // True CSS `repeat(auto-fit, minmax(min, 1fr))`: collapse empty trailing tracks so items
        // expand to fill 100% of available width across desktop and ultrawide monitors.
        let max_cols = (((avail_width + gap) / (auto_fit_min + gap)).floor() as usize).max(1);
        let count = max_cols.min(item_count.max(1)).max(1);
        let col_w = ((avail_width - gap * ((count - 1) as f32)) / (count as f32)).max(1.0);
        return vec![col_w; count];
    }
    if tracks.is_empty() {
        return vec![avail_width];
    }
    let total_gaps = gap * ((tracks.len().saturating_sub(1)) as f32);
    let mut fixed = 0.0_f32;
    let mut fr_sum = 0.0_f32;
    for &t in tracks {
        match t {
            GridTrack::Px(px) => fixed += px,
            GridTrack::Fr(fr) => fr_sum += fr.max(0.0),
            GridTrack::Auto => fr_sum += 1.0,
            GridTrack::MinMax(min_w, _) => {
                fixed += min_w;
                fr_sum += 1.0;
            }
        }
    }
    let rem = (avail_width - total_gaps - fixed).max(0.0);
    tracks
        .iter()
        .map(|&t| match t {
            GridTrack::Px(px) => px,
            GridTrack::Fr(fr) if fr_sum > 0.0 => rem * (fr / fr_sum),
            GridTrack::Auto if fr_sum > 0.0 => rem / fr_sum,
            GridTrack::MinMax(min_w, max_w) => {
                let extra = if fr_sum > 0.0 { rem / fr_sum } else { 0.0 };
                (min_w + extra).clamp(min_w, max_w)
            }
            _ => 0.0,
        })
        .collect()
}

/// Computes viewport-aware anchor position with automatic axis flipping so dropdowns and
/// context menus never clip past window edges (Modern Web Guidance `viewport-aware-dropdowns`).
fn compute_anchor_position(
    anchor: Rect,
    popup_size: Size,
    placement: AnchorPlacement,
    offset: f32,
    viewport: Size,
) -> Point {
    let margin = 8.0_f32;
    let mut x = match placement {
        AnchorPlacement::BottomStart | AnchorPlacement::TopStart => anchor.left(),
        AnchorPlacement::BottomEnd | AnchorPlacement::TopEnd => anchor.right() - popup_size.width,
        AnchorPlacement::RightStart => anchor.right() + offset,
        AnchorPlacement::LeftStart => anchor.left() - popup_size.width - offset,
    };
    let mut y = match placement {
        AnchorPlacement::BottomStart | AnchorPlacement::BottomEnd => anchor.bottom() + offset,
        AnchorPlacement::TopStart | AnchorPlacement::TopEnd => {
            anchor.top() - popup_size.height - offset
        }
        AnchorPlacement::RightStart | AnchorPlacement::LeftStart => anchor.top(),
    };

    // Flip vertically only for vertical placements (Bottom*/Top*); side menus clamp cleanly.
    if matches!(
        placement,
        AnchorPlacement::BottomStart
            | AnchorPlacement::BottomEnd
            | AnchorPlacement::TopStart
            | AnchorPlacement::TopEnd
    ) {
        if y + popup_size.height + margin > viewport.height {
            let flipped = anchor.top() - popup_size.height - offset;
            if flipped >= margin {
                y = flipped;
            }
        } else if y < margin {
            let flipped = anchor.bottom() + offset;
            if flipped + popup_size.height + margin <= viewport.height {
                y = flipped;
            }
        }
    }

    // Flip horizontally if overflowing right/left.
    if x + popup_size.width + margin > viewport.width {
        let flipped = match placement {
            AnchorPlacement::RightStart => anchor.left() - popup_size.width - offset,
            _ => anchor.right() - popup_size.width,
        };
        if flipped >= margin {
            x = flipped;
        }
    } else if x < margin {
        let flipped = match placement {
            AnchorPlacement::LeftStart => anchor.right() + offset,
            _ => anchor.left(),
        };
        if flipped + popup_size.width + margin <= viewport.width {
            x = flipped;
        }
    }

    Point::new(
        x.clamp(
            margin,
            (viewport.width - popup_size.width - margin).max(margin),
        ),
        y.clamp(
            margin,
            (viewport.height - popup_size.height - margin).max(margin),
        ),
    )
}
