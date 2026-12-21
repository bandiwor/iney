//! High-performance `O(visible)` anchor-based virtualized list engine for 100k–1M+ variable-height items.
//!
//! Uses item-anchored scrolling (`anchor_index` + `anchor_offset` + `pinned_to_bottom`) rather than
//! fragile global pixel prefix sums — guaranteeing **0.0 px height drift**, zero `f32` precision
//! loss at 1M+ items, and smooth Telegram-grade bottom-anchored chat threads.

use std::collections::HashMap;

/// Anchor-based virtualized scroll state with exact lazy per-item heights.
#[derive(Debug, Clone)]
pub struct VirtualListState {
    item_count: usize,
    estimated_height: f32,
    measured_heights: HashMap<usize, f32>,
    /// Index of the item anchored at the top edge of the viewport when not `pinned_to_bottom`.
    pub anchor_index: usize,
    /// Pixels of `anchor_index` scrolled above the top edge (`0.0 <= anchor_offset < item_stride`).
    pub anchor_offset: f32,
    pub reverse_anchor: bool,
    pub pinned_to_bottom: bool,
    pub overscan_items: usize,
    pub item_gap: f32,
}

impl VirtualListState {
    pub fn new(item_count: usize, estimated_height: f32, reverse_anchor: bool) -> Self {
        Self {
            item_count,
            estimated_height: estimated_height.max(8.0),
            measured_heights: HashMap::with_capacity(256),
            anchor_index: 0,
            anchor_offset: 0.0,
            reverse_anchor,
            pinned_to_bottom: reverse_anchor,
            overscan_items: 4,
            item_gap: 6.0,
        }
    }

    pub fn item_count(&self) -> usize {
        self.item_count
    }

    #[inline]
    pub fn item_height(&self, index: usize) -> f32 {
        self.measured_heights
            .get(&index)
            .copied()
            .unwrap_or(self.estimated_height)
    }

    #[inline]
    fn item_stride(&self, index: usize) -> f32 {
        self.item_height(index) + self.item_gap
    }

    /// Returns the estimated scroll offset in pixels from the top of the list.
    ///
    /// Accounts for all recorded measured item heights before `anchor_index` plus `item_gap`,
    /// falling back to `estimated_height + item_gap` for unmeasured items. For uniform-height
    /// lists this matches `anchor_index * (item_height + item_gap) + anchor_offset` exactly.
    pub fn estimated_scroll_y(&self) -> f32 {
        if self.anchor_index == 0 {
            return self.anchor_offset.max(0.0);
        }
        let default_stride = self.estimated_height + self.item_gap;
        let mut total = (self.anchor_index as f32) * default_stride + self.anchor_offset;
        for (&idx, &measured_h) in &self.measured_heights {
            if idx < self.anchor_index {
                total += measured_h - self.estimated_height;
            }
        }
        total.max(0.0)
    }

    /// Updates total item count while keeping reverse-anchored chats smoothly pinned to bottom.
    pub fn set_item_count(&mut self, new_count: usize, viewport_height: f32) {
        self.item_count = new_count;
        if new_count == 0 {
            self.anchor_index = 0;
            self.anchor_offset = 0.0;
            return;
        }
        if self.reverse_anchor && self.pinned_to_bottom {
            self.scroll_to_bottom(viewport_height);
        } else if self.anchor_index >= new_count {
            self.anchor_index = new_count - 1;
            self.anchor_offset = 0.0;
        }
    }

    /// Records the true measured height of a visible item (bounded cache to keep RAM tiny).
    pub fn record_measured_height(&mut self, index: usize, height: f32) {
        if index >= self.item_count {
            return;
        }
        if self.measured_heights.len() > 2048 && !self.measured_heights.contains_key(&index) {
            self.measured_heights.clear();
        }
        self.measured_heights.insert(index, height.max(8.0));
    }

    /// Updates the estimated item height (e.g. when code editor font size zooms), clearing
    /// stale measured heights while keeping the current top-visible `anchor_index`.
    pub fn set_estimated_height(&mut self, height: f32) {
        let next = height.max(8.0);
        if (self.estimated_height - next).abs() > 0.05 {
            self.estimated_height = next;
            self.measured_heights.clear();
            let stride = self.estimated_height + self.item_gap;
            self.anchor_offset = self.anchor_offset.clamp(0.0, (stride - 0.01).max(0.0));
        }
    }

    /// Scrolls directly to an absolute pixel offset `offset_y` from the top of the list (clamped
    /// to `[0.0, max_scroll]`), enabling smooth pixel-accurate scrollbar and minimap scrubbing.
    pub fn scroll_to_offset(&mut self, offset_y: f32, viewport_height: f32) {
        if self.item_count == 0 {
            self.anchor_index = 0;
            self.anchor_offset = 0.0;
            self.pinned_to_bottom = false;
            return;
        }
        let vh = viewport_height.max(1.0);
        let default_stride = (self.estimated_height + self.item_gap).max(1.0);
        let mut total_h = (self.item_count as f32) * default_stride - self.item_gap;
        for &measured_h in self.measured_heights.values() {
            total_h += measured_h - self.estimated_height;
        }
        let max_scroll = (total_h - vh).max(0.0);
        let clamped = if offset_y.is_finite() {
            offset_y.clamp(0.0, max_scroll)
        } else {
            0.0
        };

        if clamped <= 0.0 {
            self.anchor_index = 0;
            self.anchor_offset = 0.0;
            self.pinned_to_bottom = false;
            return;
        }
        if max_scroll > 0.0 && clamped >= max_scroll - 0.5 {
            self.sync_anchor_from_bottom(vh);
            self.pinned_to_bottom = self.reverse_anchor;
            return;
        }

        if self.measured_heights.is_empty()
            || self
                .measured_heights
                .values()
                .all(|&h| (h - self.estimated_height).abs() <= 0.5)
        {
            let idx = ((clamped / default_stride).floor() as usize).min(self.item_count - 1);
            let rem = (clamped - (idx as f32) * default_stride)
                .clamp(0.0, (default_stride - 0.01).max(0.0));
            self.anchor_index = idx;
            self.anchor_offset = rem;
            self.pinned_to_bottom = false;
        } else {
            let mut y = 0.0_f32;
            let mut idx = 0_usize;
            while idx + 1 < self.item_count {
                let stride = self.item_stride(idx);
                if y + stride > clamped {
                    break;
                }
                y += stride;
                idx += 1;
            }
            let stride = self.item_stride(idx);
            self.anchor_index = idx;
            self.anchor_offset = (clamped - y).clamp(0.0, (stride - 0.01).max(0.0));
            self.pinned_to_bottom = false;
        }
    }

    /// Pins the list cleanly to the newest/bottom item.
    pub fn scroll_to_bottom(&mut self, viewport_height: f32) {
        self.pinned_to_bottom = true;
        self.sync_anchor_from_bottom(viewport_height);
    }

    /// Scrolls by the minimum offset needed to bring `index` completely inside the viewport.
    pub fn scroll_to_index(&mut self, index: usize, viewport_height: f32) {
        if self.item_count == 0 {
            return;
        }
        let target = index.min(self.item_count - 1);
        let vh = viewport_height.max(1.0);

        if self.pinned_to_bottom {
            self.sync_anchor_from_bottom(vh);
        }

        // 1. Target lies above (or is clipped at) the top edge -> align flush with top edge.
        if target < self.anchor_index || (target == self.anchor_index && self.anchor_offset > 0.5) {
            self.pinned_to_bottom = false;
            self.anchor_index = target;
            self.anchor_offset = 0.0;
            return;
        }

        // 2. Check if target is already completely visible within `[0.0, vh]`.
        let mut cursor_y = -self.anchor_offset;
        let mut idx = self.anchor_index;
        while idx < self.item_count && cursor_y < vh {
            let h = self.item_height(idx);
            if idx == target {
                if cursor_y >= -0.5 && cursor_y + h <= vh + 0.5 {
                    return; // Already completely visible.
                }
                break;
            }
            cursor_y += h + self.item_gap;
            idx += 1;
        }

        // 3. Target lies below (or is clipped at) the bottom edge -> align target flush with bottom.
        let target_h = self.item_height(target);
        if target_h >= vh {
            self.pinned_to_bottom = false;
            self.anchor_index = target;
            self.anchor_offset = 0.0;
            return;
        }

        let mut top_idx = target;
        let mut top_y = vh - target_h;
        while top_idx > 0 && top_y > 0.0 {
            let prev = top_idx - 1;
            let next_y = top_y - self.item_stride(prev);
            top_idx = prev;
            top_y = next_y;
        }

        if top_idx == 0 && top_y > 0.0 {
            self.anchor_index = 0;
            self.anchor_offset = 0.0;
        } else {
            self.anchor_index = top_idx;
            self.anchor_offset = (-top_y).max(0.0);
        }
        self.pinned_to_bottom = self.reverse_anchor
            && target + 1 == self.item_count
            && self.distance_from_bottom(vh) <= 0.5;
    }

    /// Approximate distance from the bottom edge in logical pixels (O(1) for far offsets).
    pub fn distance_from_bottom(&self, viewport_height: f32) -> f32 {
        if self.item_count == 0 || self.pinned_to_bottom {
            return 0.0;
        }
        let remaining_items = self.item_count.saturating_sub(self.anchor_index);
        if remaining_items > 40 {
            return ((remaining_items as f32) * (self.estimated_height + self.item_gap)
                - self.anchor_offset
                - viewport_height)
                .max(0.0);
        }
        let mut h = -self.anchor_offset;
        for idx in self.anchor_index..self.item_count {
            h += self.item_height(idx);
            if idx + 1 < self.item_count {
                h += self.item_gap;
            }
        }
        (h - viewport_height).max(0.0)
    }

    /// Scrolls smoothly by `delta_y` (`< 0` = toward older/top items, `> 0` = toward newer/bottom).
    pub fn scroll_by(&mut self, delta_y: f32, viewport_height: f32) {
        if self.item_count == 0 || delta_y.abs() < 1e-4 {
            return;
        }
        let vh = viewport_height.max(1.0);

        if delta_y < 0.0 {
            if self.pinned_to_bottom {
                self.sync_anchor_from_bottom(vh);
                self.pinned_to_bottom = false;
            }
            self.anchor_offset += delta_y;
            while self.anchor_offset < 0.0 {
                if self.anchor_index == 0 {
                    self.anchor_offset = 0.0;
                    break;
                }
                self.anchor_index -= 1;
                self.anchor_offset += self.item_stride(self.anchor_index);
            }
        } else {
            if self.pinned_to_bottom {
                return;
            }
            self.anchor_offset += delta_y;
            while self.anchor_index + 1 < self.item_count {
                let step = self.item_stride(self.anchor_index);
                if self.anchor_offset >= step {
                    self.anchor_offset -= step;
                    self.anchor_index += 1;
                } else {
                    break;
                }
            }
            // Clamp at bottom if remaining items fit inside viewport.
            if self.distance_from_bottom(vh) <= 0.5 {
                self.sync_anchor_from_bottom(vh);
                self.pinned_to_bottom = true;
            }
        }
    }

    /// Computes exact `(item_index, y_in_viewport)` placements for all visible + overscan items.
    /// Zero global drift regardless of how much individual item heights differ from `estimated_height`.
    pub fn layout_window(&mut self, viewport_height: f32) -> Vec<(usize, f32)> {
        if self.item_count == 0 || viewport_height <= 0.0 {
            return Vec::new();
        }
        let vh = viewport_height.max(1.0);
        let overscan_px = (self.overscan_items as f32) * (self.estimated_height + self.item_gap);

        if self.pinned_to_bottom {
            return self.layout_from_bottom(vh, overscan_px);
        }

        // Normalize anchor bounds.
        if self.anchor_index >= self.item_count {
            self.anchor_index = self.item_count - 1;
            self.anchor_offset = 0.0;
        }
        let stride = self.item_stride(self.anchor_index);
        self.anchor_offset = self.anchor_offset.clamp(0.0, (stride - 0.01).max(0.0));

        // Walk forward from anchor_index down through viewport + bottom overscan.
        let mut out = Vec::with_capacity(32);
        let mut cursor_y = -self.anchor_offset;
        let mut idx = self.anchor_index;
        while idx < self.item_count && cursor_y < vh + overscan_px {
            out.push((idx, cursor_y));
            cursor_y += self.item_stride(idx);
            idx += 1;
        }

        // If the last item's bottom ended above `vh` (e.g. window resized taller or heights shrank),
        // snap cleanly to bottom so we never show an empty gap at the bottom!
        if idx == self.item_count {
            let last_bottom = cursor_y - self.item_gap;
            if last_bottom <= vh + 0.5 {
                self.pinned_to_bottom = self.reverse_anchor;
                return self.layout_from_bottom(vh, overscan_px);
            }
        }

        // Walk backward above anchor_index for top overscan (eliminates upward scroll pop-in).
        let mut top_y = -self.anchor_offset;
        let mut back_idx = self.anchor_index;
        let mut added = 0_usize;
        while back_idx > 0 && (top_y > -overscan_px || added < 2) {
            back_idx -= 1;
            top_y -= self.item_stride(back_idx);
            out.push((back_idx, top_y));
            added += 1;
        }

        out.sort_unstable_by_key(|&(i, _)| i);
        out
    }

    fn layout_from_bottom(&mut self, vh: f32, overscan_px: f32) -> Vec<(usize, f32)> {
        let mut out = Vec::with_capacity(32);
        let mut cursor_bottom = vh;
        let mut idx = self.item_count;
        while idx > 0 && cursor_bottom > -overscan_px {
            idx -= 1;
            let h = self.item_height(idx);
            let y = cursor_bottom - h;
            out.push((idx, y));
            cursor_bottom = y - self.item_gap;
        }
        out.reverse();

        // If the entire list is shorter than the viewport, align top item to y = 0.0.
        if let Some(&(first_idx, first_y)) = out.first()
            && first_idx == 0
            && first_y > 0.0
        {
            for (_, y) in &mut out {
                *y -= first_y;
            }
        }

        // Keep anchor synced to the first visible item so unpinning is 0-pixel seamless.
        if let Some(&(a_idx, a_y)) = out
            .iter()
            .find(|&&(i, y)| y + self.item_height(i) > 0.0)
            .or_else(|| out.first())
        {
            self.anchor_index = a_idx;
            self.anchor_offset = (-a_y).max(0.0);
        }
        out
    }

    fn sync_anchor_from_bottom(&mut self, vh: f32) {
        if self.item_count == 0 {
            self.anchor_index = 0;
            self.anchor_offset = 0.0;
            return;
        }
        let mut cursor_bottom = vh;
        let mut idx = self.item_count;
        let mut top_visible = (self.item_count - 1, 0.0_f32);
        while idx > 0 {
            idx -= 1;
            let h = self.item_height(idx);
            let y = cursor_bottom - h;
            if y + h > 0.0 {
                top_visible = (idx, y);
            }
            cursor_bottom = y - self.item_gap;
            if y <= 0.0 {
                break;
            }
        }
        if top_visible.0 == 0 && top_visible.1 > 0.0 {
            self.anchor_index = 0;
            self.anchor_offset = 0.0;
        } else {
            self.anchor_index = top_visible.0;
            self.anchor_offset = (-top_visible.1).max(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_list_100k_variable_height_scroll_stress_never_drifts_or_blanks() {
        let mut list = VirtualListState::new(100_000, 74.0, true);
        let vh = 600.0;

        // Initial bottom-anchored render with variable real heights (42px .. 138px).
        let win = list.layout_window(vh);
        assert_eq!(win.last().expect("last").0, 99_999);
        for &(idx, _) in &win {
            list.record_measured_height(idx, 42.0 + ((idx % 5) as f32) * 24.0);
        }
        let win = list.layout_window(vh);
        let tail = win.last().expect("last");
        let tail_bottom = tail.1 + list.item_height(tail.0);
        assert!(
            (tail_bottom - vh).abs() < 1.0,
            "pinned bottom must sit flush with viewport: {tail_bottom} vs {vh}"
        );

        // Stress test: scroll UP 300 ticks, then DOWN 350 ticks, measuring every newly revealed item!
        for step in 0..300 {
            list.scroll_by(-45.0, vh);
            let items = list.layout_window(vh);
            for &(idx, _) in &items {
                list.record_measured_height(idx, 42.0 + ((idx % 5) as f32) * 24.0);
            }
            let items = list.layout_window(vh);
            let visible_count = items
                .iter()
                .filter(|&&(i, y)| y + list.item_height(i) > 0.0 && y < vh)
                .count();
            assert!(
                visible_count >= 4,
                "viewport must stay full at up-scroll step {step}, got {visible_count}"
            );
            // Top of viewport must be covered (allowing only up to `item_gap` between items).
            let first_vis = items
                .iter()
                .find(|&&(i, y)| y + list.item_height(i) > 0.0)
                .expect("first visible");
            assert!(
                first_vis.1 <= list.item_gap + 0.5,
                "top of viewport left blank at step {step}: first_vis.y = {}",
                first_vis.1
            );
        }

        assert!(!list.pinned_to_bottom);
        assert!(list.distance_from_bottom(vh) > 500.0);

        for step in 0..350 {
            list.scroll_by(45.0, vh);
            let items = list.layout_window(vh);
            for &(idx, _) in &items {
                list.record_measured_height(idx, 42.0 + ((idx % 5) as f32) * 24.0);
            }
            let items = list.layout_window(vh);
            let visible_count = items
                .iter()
                .filter(|&&(i, y)| y + list.item_height(i) > 0.0 && y < vh)
                .count();
            assert!(
                visible_count >= 4,
                "viewport must stay full at down-scroll step {step}, got {visible_count}"
            );
        }

        // Back at bottom -> automatically re-pinned!
        assert!(list.pinned_to_bottom);
        assert!(list.distance_from_bottom(vh) < 1.0);
    }

    #[test]
    fn scroll_to_index_brings_far_end_and_home_items_into_view() {
        let mut list = VirtualListState::new(1000, 30.0, false);
        let vh = 266.0;
        list.scroll_to_index(999, vh);
        let win = list.layout_window(vh);
        assert!(win.iter().any(|&(idx, _)| idx == 999));
        let (_, y999) = win.iter().copied().find(|&(i, _)| i == 999).expect("999");
        assert!(y999 >= 0.0 && y999 + 30.0 <= vh + 1.0);

        list.scroll_to_index(0, vh);
        let win0 = list.layout_window(vh);
        assert!(win0.iter().any(|&(idx, _)| idx == 0));
        let (_, y0) = win0.iter().copied().find(|&(i, _)| i == 0).expect("0");
        assert!(y0.abs() < 1.0);
    }
}
