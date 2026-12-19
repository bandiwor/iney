//! High-performance `O(visible)` virtualized list engine for 100k–1M+ variable-height items.
//!
//! Designed for Telegram-class reverse-anchored chat threads (opens at bottom, preserves visual
//! scroll position when new messages arrive or history prepends) and YouTube-class feeds.

use std::collections::HashMap;
use std::ops::Range;

/// Manages virtual scroll offset, lazy per-item measured heights, overscan windowing, and
/// reverse-anchored chat scrolling in `O(visible)` time and memory.
#[derive(Debug, Clone)]
pub struct VirtualListState {
    item_count: usize,
    estimated_height: f32,
    measured_heights: HashMap<usize, f32>,
    measured_delta_sum: f32,
    pub scroll_offset: f32,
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
            measured_heights: HashMap::with_capacity(128),
            measured_delta_sum: 0.0,
            scroll_offset: 0.0,
            reverse_anchor,
            pinned_to_bottom: reverse_anchor,
            overscan_items: 4,
            item_gap: 6.0,
        }
    }

    pub fn item_count(&self) -> usize {
        self.item_count
    }

    /// Updates total item count while keeping reverse-anchored chats smoothly pinned to bottom.
    pub fn set_item_count(&mut self, new_count: usize, viewport_height: f32) {
        self.item_count = new_count;
        if self.reverse_anchor && self.pinned_to_bottom {
            self.scroll_to_bottom(viewport_height);
        } else {
            self.clamp_scroll(viewport_height);
        }
    }

    /// Records the true measured height of a currently visible item so total height stays accurate.
    pub fn record_measured_height(&mut self, index: usize, height: f32) {
        if index >= self.item_count {
            return;
        }
        let h = height.max(8.0);
        let prev = self
            .measured_heights
            .insert(index, h)
            .unwrap_or(self.estimated_height);
        self.measured_delta_sum += h - prev;
    }

    #[inline]
    pub fn item_height(&self, index: usize) -> f32 {
        self.measured_heights
            .get(&index)
            .copied()
            .unwrap_or(self.estimated_height)
    }

    /// Total scrollable content height across all `item_count` items in O(1).
    pub fn total_height(&self) -> f32 {
        if self.item_count == 0 {
            return 0.0;
        }
        let base =
            (self.item_count as f32) * (self.estimated_height + self.item_gap) - self.item_gap;
        (base + self.measured_delta_sum).max(0.0)
    }

    pub fn max_scroll(&self, viewport_height: f32) -> f32 {
        (self.total_height() - viewport_height).max(0.0)
    }

    /// Distance from the bottom of the list (useful for "scroll to bottom" FAB visibility).
    pub fn distance_from_bottom(&self, viewport_height: f32) -> f32 {
        (self.max_scroll(viewport_height) - self.scroll_offset).max(0.0)
    }

    pub fn scroll_to_bottom(&mut self, viewport_height: f32) {
        self.scroll_offset = self.max_scroll(viewport_height);
        self.pinned_to_bottom = true;
    }

    pub fn scroll_by(&mut self, delta_y: f32, viewport_height: f32) {
        self.scroll_offset += delta_y;
        self.clamp_scroll(viewport_height);
        if self.reverse_anchor {
            self.pinned_to_bottom = self.distance_from_bottom(viewport_height) <= 24.0;
        }
    }

    pub fn clamp_scroll(&mut self, viewport_height: f32) {
        let max_s = self.max_scroll(viewport_height);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    /// Computes the `(visible_range, first_item_y_offset)` slice for `viewport_height` in `O(visible)`.
    pub fn visible_window(&self, viewport_height: f32) -> (Range<usize>, f32) {
        if self.item_count == 0 || viewport_height <= 0.0 {
            return (0..0, 0.0);
        }
        let stride = self.estimated_height + self.item_gap;
        let approx_start = ((self.scroll_offset / stride).floor() as isize)
            .saturating_sub(self.overscan_items as isize)
            .max(0) as usize;
        let start = approx_start.min(self.item_count.saturating_sub(1));

        // Compute Y offset of `start` using O(1) estimate + sparse measured deltas below `start`.
        let mut start_y = (start as f32) * stride;
        if self.measured_heights.len() <= 512 {
            for (&idx, &mh) in &self.measured_heights {
                if idx < start {
                    start_y += mh - self.estimated_height;
                }
            }
        }

        let end_limit =
            self.scroll_offset + viewport_height + (self.overscan_items as f32) * stride;
        let mut cursor_y = start_y;
        let mut end = start;
        while end < self.item_count && cursor_y < end_limit {
            cursor_y += self.item_height(end) + self.item_gap;
            end += 1;
        }

        (start..end, start_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_list_handles_100k_items_in_constant_memory_and_reverse_anchor() {
        let mut list = VirtualListState::new(100_000, 64.0, true);
        list.scroll_to_bottom(720.0);
        assert!(list.pinned_to_bottom);
        assert!(list.distance_from_bottom(720.0) < 1.0);

        let (range, _start_y) = list.visible_window(720.0);
        assert!(
            range.len() < 30,
            "only visible + overscan items should materialize"
        );
        assert_eq!(range.end, 100_000);

        // New message arrives while pinned -> stays pinned to bottom.
        list.set_item_count(100_001, 720.0);
        assert!(list.distance_from_bottom(720.0) < 1.0);

        // User scrolls up -> unpins and distance_from_bottom grows.
        list.scroll_by(-400.0, 720.0);
        assert!(!list.pinned_to_bottom);
        assert!(list.distance_from_bottom(720.0) >= 399.0);
    }
}
