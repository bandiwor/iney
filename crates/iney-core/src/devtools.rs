//! Opt-in `DevTools` Inspector (`feature = "devtools"` — completely stripped from default/release
//! builds with `0` bytes overhead when disabled).
//!
//! Provides:
//! - [`FrameTimingRing`]: 256-frame sliding window computing median, `p95`, and `p99` frame times;
//! - [`SceneInspection`]: live snapshot of the scene hierarchy, layout bounds, dirty flags, and focus;
//! - [`devtools_overlay`]: interactive HUD + layout wireframe overlay built directly on [`crate::canvas`].

#![cfg(feature = "devtools")]

use iney_math::{Color, Corners, Point, Rect};
use iney_reactive::Signal;
use iney_render::Brush;

use crate::builder::{View, canvas, col, row, stack, text, text_reactive};
use crate::scene::{DirtyFlags, Scene};
use crate::{NodeId, Role};

const TIMING_CAPACITY: usize = 256;

/// Fixed-capacity sliding window of recent frame durations (ms) computing median, `p95`, and `p99`.
#[derive(Debug, Clone)]
pub struct FrameTimingRing {
    samples: [f32; TIMING_CAPACITY],
    len: usize,
    cursor: usize,
}

impl Default for FrameTimingRing {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameTimingRing {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            samples: [0.0; TIMING_CAPACITY],
            len: 0,
            cursor: 0,
        }
    }

    /// Records a frame duration in milliseconds (`O(1)`, zero allocations).
    pub fn push(&mut self, frame_ms: f32) {
        self.samples[self.cursor] = frame_ms.max(0.0);
        self.cursor = (self.cursor + 1) % TIMING_CAPACITY;
        if self.len < TIMING_CAPACITY {
            self.len += 1;
        }
    }

    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns recorded samples in chronological order (oldest -> newest).
    #[must_use]
    pub fn chronological(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.len);
        if self.len < TIMING_CAPACITY {
            out.extend_from_slice(&self.samples[..self.len]);
        } else {
            out.extend_from_slice(&self.samples[self.cursor..]);
            out.extend_from_slice(&self.samples[..self.cursor]);
        }
        out
    }

    #[must_use]
    pub fn percentile(&self, p: f32) -> f32 {
        if self.len == 0 {
            return 0.0;
        }
        let mut sorted = self.chronological();
        sorted.sort_by(f32::total_cmp);
        let idx = (((sorted.len() - 1) as f32) * p.clamp(0.0, 1.0)).round() as usize;
        sorted[idx.min(sorted.len() - 1)]
    }

    #[must_use]
    pub fn median_ms(&self) -> f32 {
        self.percentile(0.50)
    }

    #[must_use]
    pub fn p95_ms(&self) -> f32 {
        self.percentile(0.95)
    }

    #[must_use]
    pub fn p99_ms(&self) -> f32 {
        self.percentile(0.99)
    }

    #[must_use]
    pub fn max_ms(&self) -> f32 {
        self.percentile(1.0)
    }
}

/// Summary of a single live node captured for `DevTools` inspection and wireframe overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct InspectorNodeSummary {
    pub id: NodeId,
    pub depth: u16,
    pub role: Role,
    pub label: Option<String>,
    pub bounds: Rect,
    pub visible: bool,
    pub dirty: bool,
    pub child_count: usize,
}

/// Complete scene graph snapshot produced by [`Scene::inspect`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SceneInspection {
    pub live_nodes: usize,
    pub dirty_nodes: u32,
    pub focused: Option<NodeId>,
    pub active_modal: Option<NodeId>,
    pub nodes: Vec<InspectorNodeSummary>,
}

impl Scene {
    /// Captures a live `DevTools` inspection snapshot of the scene tree, layout bounds, and dirty
    /// counts (`#[cfg(feature = "devtools")]` only).
    #[must_use]
    pub fn inspect(&self) -> SceneInspection {
        let mut nodes = Vec::new();
        if let Some(root) = self.root() {
            collect_inspection(self, root, 0, &mut nodes);
        }
        SceneInspection {
            live_nodes: self.live_node_count(),
            dirty_nodes: self.last_dirty_node_count(),
            focused: self.focused_node(),
            active_modal: self.active_modal(),
            nodes,
        }
    }
}

fn collect_inspection(scene: &Scene, id: NodeId, depth: u16, out: &mut Vec<InspectorNodeSummary>) {
    let Some(node) = scene.node(id) else {
        return;
    };
    out.push(InspectorNodeSummary {
        id,
        depth,
        role: node.semantics.role,
        label: node.semantics.label().map(ToOwned::to_owned),
        bounds: scene.node_rect(id),
        visible: node.is_displayed(),
        dirty: node.dirty != DirtyFlags::NONE,
        child_count: node.children.len(),
    });
    for &cid in &node.children {
        collect_inspection(scene, cid, depth.saturating_add(1), out);
    }
}

/// Renders an opt-in `DevTools` HUD overlay displaying layout wireframes, dirty/live node counts,
/// and a real-time `median` / `p95` / `p99` frame-time sparkline chart.
pub fn devtools_overlay(
    content: View,
    inspection: Signal<SceneInspection>,
    timings: Signal<FrameTimingRing>,
    show_wireframes: Signal<bool>,
) -> View {
    let wireframe_canvas = canvas(move |ctx| {
        if !show_wireframes.get_untracked() {
            return;
        }
        let snap = inspection.get_untracked();
        for node in &snap.nodes {
            if !node.visible || node.bounds.width() < 1.0 || node.bounds.height() < 1.0 {
                continue;
            }
            let color = if node.dirty {
                Color::from_srgb(1.0, 0.35, 0.25, 0.85)
            } else {
                Color::from_srgb(0.25, 0.75, 1.0, 0.40)
            };
            ctx.stroke_rect(node.bounds, Corners::ZERO, 1.0, color);
        }
    })
    .w_full()
    .h_full()
    .invalidate_canvas_when(move || {
        let _ = show_wireframes.get();
        let _ = inspection.get();
    });

    let sparkline = canvas(move |ctx| {
        let ring = timings.get_untracked();
        let samples = ring.chronological();
        let w = ctx.size().width.max(1.0);
        let h = ctx.size().height.max(1.0);
        ctx.fill_rect(
            Rect::new(0.0, 0.0, w, h),
            Corners::all(4.0),
            Brush::Solid(Color::from_srgb(0.08, 0.10, 0.14, 0.90)),
        );
        if samples.is_empty() {
            return;
        }
        let max_ms = ring.max_ms().max(16.67);
        let bar_w = (w / (samples.len() as f32)).max(1.0);
        for (i, &ms) in samples.iter().enumerate() {
            let frac = (ms / max_ms).clamp(0.05, 1.0);
            let bh = frac * (h - 4.0);
            let bar_col = if ms > 16.67 {
                Color::from_srgb(0.95, 0.30, 0.25, 0.95)
            } else if ms > 8.33 {
                Color::from_srgb(0.95, 0.75, 0.20, 0.95)
            } else {
                Color::from_srgb(0.20, 0.85, 0.50, 0.95)
            };
            ctx.fill_rect(
                Rect::new((i as f32) * bar_w, h - bh - 2.0, (bar_w - 0.5).max(1.0), bh),
                Corners::ZERO,
                Brush::Solid(bar_col),
            );
        }
        // 16.67ms (60 FPS) budget reference line.
        let line_y = h - ((16.67 / max_ms).clamp(0.0, 1.0) * (h - 4.0)) - 2.0;
        ctx.draw_line(
            Point::new(0.0, line_y),
            Point::new(w, line_y),
            1.0,
            Color::WHITE.with_alpha(0.35),
        );
    })
    .w(220.0)
    .h(48.0)
    .invalidate_canvas_when(move || {
        let _ = timings.get();
    });

    let hud_card = col()
        .w(244.0)
        .p(10.0)
        .gap(6.0)
        .rounded(8.0)
        .bg(Color::from_srgb(0.06, 0.08, 0.12, 0.92))
        .border(1.0, Color::WHITE.with_alpha(0.18))
        .child(text("Iney `DevTools`"))
        .child(text_reactive(move || {
            let t = timings.get();
            format!(
                "p50 {:.2}ms · p95 {:.2}ms · p99 {:.2}ms",
                t.median_ms(),
                t.p95_ms(),
                t.p99_ms()
            )
        }))
        .child(text_reactive(move || {
            let s = inspection.get();
            format!("Nodes: {} · Dirty: {}", s.live_nodes, s.dirty_nodes)
        }))
        .child(sparkline);

    stack()
        .w_full()
        .h_full()
        .child(content)
        .child(wireframe_canvas)
        .child(
            row()
                .w_full()
                .p(10.0)
                .justify(crate::Justify::End)
                .child(hud_card),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::HeadlessApp;
    use iney_reactive::create_signal;

    #[test]
    fn frame_timing_ring_computes_percentiles_and_devtools_overlay_renders() {
        iney_reactive::reset_runtime();
        let mut ring = FrameTimingRing::new();
        for i in 1..=100 {
            ring.push(i as f32 * 0.1); // 0.1ms .. 10.0ms
        }
        assert_eq!(ring.len(), 100);
        assert!((ring.median_ms() - 5.0).abs() <= 0.2);
        assert!((ring.p95_ms() - 9.5).abs() <= 0.2);
        assert!((ring.p99_ms() - 9.9).abs() <= 0.2);

        let ring_sig = create_signal(ring);
        let insp_sig = create_signal(SceneInspection::default());
        let wire_sig = create_signal(true);

        let mut app = HeadlessApp::new(400, 240, 1.0, Color::BLACK, move |_, _| {
            devtools_overlay(
                col().w_full().h_full().p(12.0).child(text("Target UI")),
                insp_sig,
                ring_sig,
                wire_sig,
            )
        });
        app.render_frame().expect("initial frame");
        let snap = app.scene().inspect();
        assert!(snap.live_nodes >= 5);
        insp_sig.set(snap);
        app.render_frame().expect("devtools overlay frame");
    }
}
