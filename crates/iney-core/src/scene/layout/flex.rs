//! Flex row, flex column, and wrapped flex row measurement and child positioning.

use iney_math::{Edges, Point, Size};
use iney_text::TextEngine;

use super::super::Scene;
use super::push_unique_overlay;
use crate::style::{Align, DisplayMode, Justify, Length, OverlayKind, Style};
use crate::{BoxConstraints, NodeId};

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn layout_flex(
        &mut self,
        children: &[NodeId],
        is_row: bool,
        main_definite: bool,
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
                    push_unique_overlay(overlays, cid);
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
                    let w_min = if main_definite { w } else { 0.0 };
                    let h_min =
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.vertical_sum()).max(0.0)
                        } else {
                            0.0
                        };
                    BoxConstraints {
                        min: Size::new(w_min, h_min),
                        max: Size::new(w, (cross_limit - margin.vertical_sum()).max(0.0)),
                    }
                } else {
                    let h = (share - margin.vertical_sum()).max(0.0).min(c_max_h);
                    let h_min = if main_definite { h } else { 0.0 };
                    let w_min =
                        if align == Align::Stretch && cross_definite && cross_limit.is_finite() {
                            (cross_limit - margin.horizontal_sum()).max(0.0)
                        } else {
                            0.0
                        };
                    BoxConstraints {
                        min: Size::new(w_min, h_min),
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

    pub(super) fn layout_flex_row_wrap(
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
                push_unique_overlay(overlays, cid);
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

    pub(super) fn position_flex_row_wrap(
        &mut self,
        flow_children: &[NodeId],
        style: &Style,
        content_origin: Point,
        inner_w: f32,
    ) {
        // Partition children into wrapped lines (flat storage, zero nested Vecs) so each
        // line honors both `justify` and `align`.
        let mut items: Vec<(NodeId, Size, Edges)> = Vec::with_capacity(flow_children.len());
        let mut lines: Vec<(usize, usize, f32, f32)> = Vec::new();
        let mut line_start = 0_usize;
        let mut cur_w = 0.0_f32;
        let mut cur_h = 0.0_f32;

        for &cid in flow_children {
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
                    Align::Center => cmargin.top + (cross_avail - csize.height).max(0.0) * 0.5,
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

    pub(super) fn position_flex(
        &mut self,
        flow_children: &[NodeId],
        style: &Style,
        content_origin: Point,
        inner_w: f32,
        inner_h: f32,
    ) {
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

        for &cid in flow_children {
            let csize = self.rect_unchecked(cid).size;
            let cmargin = self.node(cid).map_or(Edges::ZERO, |c| c.style.margin());
            let child_origin = if is_row {
                let cross_avail = (inner_h - cmargin.vertical_sum()).max(0.0);
                let cy = match style.align {
                    Align::Start | Align::Stretch => cmargin.top,
                    Align::Center => cmargin.top + (cross_avail - csize.height).max(0.0) * 0.5,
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
                    Align::Center => cmargin.left + (cross_avail - csize.width).max(0.0) * 0.5,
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
}
