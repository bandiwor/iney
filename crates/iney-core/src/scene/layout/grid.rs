//! CSS-grid track sizing (`Px`, `Fr`, `Auto`, `MinMax`, `auto-fit`) and cell placement.

use iney_math::{Point, Size};
use iney_text::TextEngine;

use super::super::Scene;
use super::push_unique_overlay;
use crate::style::{DisplayMode, GridTrack, OverlayKind, Style};
use crate::{BoxConstraints, NodeId};

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn layout_grid(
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
                push_unique_overlay(overlays, cid);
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

    pub(super) fn position_grid(
        &mut self,
        flow_children: &[NodeId],
        style: &Style,
        content_origin: Point,
        inner_w: f32,
    ) {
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
        for &cid in flow_children {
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
        let denom = (auto_fit_min + gap).max(1.0);
        let max_cols = (((avail_width + gap) / denom).floor().max(1.0) as usize).max(1);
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
            GridTrack::Px(px) => fixed += px.max(0.0),
            GridTrack::Fr(fr) => fr_sum += fr.max(0.0),
            GridTrack::Auto => fr_sum += 1.0,
            GridTrack::MinMax(min_w, _) => {
                fixed += min_w.max(0.0);
                fr_sum += 1.0;
            }
        }
    }
    let rem = (avail_width - total_gaps - fixed).max(0.0);
    tracks
        .iter()
        .map(|&t| match t {
            GridTrack::Px(px) => px.max(0.0),
            GridTrack::Fr(fr) if fr_sum > 0.0 => rem * (fr.max(0.0) / fr_sum),
            GridTrack::Auto if fr_sum > 0.0 => rem / fr_sum,
            GridTrack::MinMax(min_w, max_w) => {
                let lo = min_w.max(0.0);
                let hi = max_w.max(lo);
                let extra = if fr_sum > 0.0 { rem / fr_sum } else { 0.0 };
                (lo + extra).clamp(lo, hi)
            }
            _ => 0.0,
        })
        .collect()
}
