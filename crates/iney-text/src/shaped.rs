//! Cached shaped & broken text layout (`ShapedText`) with `BiDi`-aware caret geometry,
//! selection rectangles, and `O(log L + line_len)` hit testing.

use iney_math::{Point, Rect, Size};
use parley::Layout;

use crate::TextBrush;

/// Cached shaped & broken text layout ready for fast measurement and painting.
pub struct ShapedText {
    pub layout: Layout<TextBrush>,
    pub scale_factor: f32,
    pub logical_size: Size,
    pub trim_top: f32,
}

impl std::fmt::Debug for ShapedText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShapedText")
            .field("logical_size", &self.logical_size)
            .field("lines", &self.layout.len())
            .finish_non_exhaustive()
    }
}

impl ShapedText {
    /// Computes the logical caret rectangle at `byte_index` (`BiDi`-aware).
    pub fn caret_rect(&self, byte_index: usize, fallback_height: f32) -> Rect {
        let inv = 1.0 / self.scale_factor;
        if let Some((line, x)) = self.layout.primary_caret(byte_index) {
            let m = line.metrics();
            let top = m.block_min_coord * inv - self.trim_top;
            let height = m.line_height * inv;
            Rect::new(x * inv, top.max(0.0), 1.75, height.max(fallback_height))
        } else {
            Rect::new(0.0, 0.0, 1.75, fallback_height)
        }
    }

    /// Computes logical selection highlight rectangles spanning `[start, end)` (single or multi-line).
    pub fn selection_rects(&self, start: usize, end: usize, fallback_height: f32) -> Vec<Rect> {
        if start >= end {
            return Vec::new();
        }
        let r0 = self.caret_rect(start, fallback_height);
        let r1 = self.caret_rect(end, fallback_height);
        if (r0.y() - r1.y()).abs() < 1.0 {
            return vec![Rect::new(
                r0.x().min(r1.x()),
                r0.y(),
                (r1.x() - r0.x()).abs().max(4.0),
                r0.height(),
            )];
        }
        let inv = 1.0 / self.scale_factor;
        let mut rects = Vec::new();
        for line in self.layout.lines() {
            let m = line.metrics();
            let top = (m.block_min_coord * inv - self.trim_top).max(0.0);
            let h = (m.line_height * inv).max(fallback_height);
            if top + h <= r0.y() + 0.5 || top >= r1.y() + r1.height() - 0.5 {
                continue;
            }
            let line_x = m.offset * inv;
            let line_w = (m.advance * inv).max(4.0);
            let line_right = line_x + line_w;
            if (top - r0.y()).abs() < 1.0 {
                rects.push(Rect::new(r0.x(), top, (line_right - r0.x()).max(4.0), h));
            } else if (top - r1.y()).abs() < 1.0 {
                rects.push(Rect::new(line_x, top, (r1.x() - line_x).max(4.0), h));
            } else {
                rects.push(Rect::new(line_x, top, line_w, h));
            }
        }
        if rects.is_empty() {
            rects.push(Rect::new(
                r0.x().min(r1.x()),
                r0.y(),
                (r1.x() - r0.x()).abs().max(4.0),
                r0.height(),
            ));
        }
        rects
    }

    /// Finds the nearest UTF-8 byte boundary in `text` to a logical `local_pos` inside this layout
    /// in `O(log L + line_len)` time (`BiDi`, ligature, and grapheme-cluster aware).
    pub fn hit_byte_index(&self, text: &str, local_pos: Point, _fallback_height: f32) -> usize {
        if text.is_empty() || self.layout.is_empty() {
            return 0;
        }
        let phys_x = local_pos.x * self.scale_factor;
        let phys_y = (local_pos.y + self.trim_top) * self.scale_factor;

        // 1. Locate target line in `O(log L)` by vertical block coordinates.
        let line_count = self.layout.len();
        let line_idx = if phys_y
            <= self
                .layout
                .get(0)
                .map_or(0.0, |l| l.metrics().block_min_coord)
        {
            0
        } else {
            let mut lo = 0_usize;
            let mut hi = line_count;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let m = self.layout.get(mid).expect("line in bounds").metrics();
                if phys_y < m.block_min_coord {
                    hi = mid;
                } else if phys_y >= m.block_max_coord {
                    lo = mid + 1;
                } else {
                    lo = mid;
                    break;
                }
            }
            lo.min(line_count - 1)
        };

        let Some(line) = self.layout.get(line_idx) else {
            return snap_char_boundary(text, text.len());
        };
        let line_range = line.text_range();
        let line_start = snap_char_boundary(text, line_range.start);
        let raw_end = snap_char_boundary(text, line_range.end);
        let mut line_end = raw_end;
        // Never position the caret past a hard line break (`\n` / `\r\n`) or soft-wrap trailing space
        // on a non-final line, since that visually belongs to the start of the following line.
        let line_slice = &text[line_start..line_end];
        if let Some(stripped) = line_slice.strip_suffix("\r\n") {
            line_end = line_start + stripped.len();
        } else if let Some(stripped) = line_slice.strip_suffix('\n') {
            line_end = line_start + stripped.len();
        } else if line_idx + 1 < line_count
            && let Some(stripped) = line_slice.strip_suffix(' ')
        {
            line_end = line_start + stripped.len();
        }

        // Handle clicks outside the line's horizontal span (or on empty lines) using paragraph
        // direction so BiDi lines snap cleanly to logical line start/end instead of interior runs.
        let m = line.metrics();
        let line_left = m.offset + m.inline_min_coord;
        let line_right = line_left + m.advance;
        let is_rtl_para = self.layout.is_rtl();
        if line.is_empty() || line_start == line_end {
            return line_start;
        }
        if phys_x <= line_left {
            return if is_rtl_para { line_end } else { line_start };
        }
        if phys_x >= line_right {
            return if is_rtl_para { line_start } else { line_end };
        }

        // 2. Inside the line's span, hit-test visual clusters in `O(line_len)` via Parley.
        let clamped_y = phys_y.clamp(
            m.block_min_coord,
            (m.block_max_coord - 0.01).max(m.block_min_coord),
        );
        if let Some((cluster, side)) =
            parley::layout::Cluster::from_point(&self.layout, phys_x, clamped_y)
        {
            let range = cluster.text_range();
            let stay_before_break = cluster.is_hard_line_break()
                || (cluster.is_soft_line_break() && cluster.is_space_or_nbsp());
            let raw = if stay_before_break {
                range.start
            } else if cluster.is_rtl() {
                if side == parley::layout::ClusterSide::Left {
                    range.end
                } else {
                    range.start
                }
            } else if side == parley::layout::ClusterSide::Left {
                range.start
            } else {
                range.end
            };
            return snap_char_boundary(text, raw);
        }

        line_start
    }
}

fn snap_char_boundary(text: &str, idx: usize) -> usize {
    let mut clamped = idx.min(text.len());
    while clamped > 0 && !text.is_char_boundary(clamped) {
        clamped -= 1;
    }
    clamped
}
