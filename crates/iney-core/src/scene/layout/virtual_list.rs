//! `VirtualList` visible-window materialization, lazy height convergence, eviction, and positioning.

use std::rc::Rc;

use iney_math::{Edges, Point, Size};
use iney_reactive::{create_scope, with_scope};
use iney_text::TextEngine;

use super::super::{NodeContent, Scene};
use crate::{BoxConstraints, NodeId};

impl Scene {
    pub(super) fn materialize_virtual_list(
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
        let parent_scope = self.node_scope(id);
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
                    // Scope BOTH `builder(idx)` and `mount(self)` under the VirtualList's
                    // enclosing reactive scope so item builders inherit `use_context` and
                    // off-screen eviction disposes all signals, effects, and animations cleanly!
                    let (row_scope, cid) = if let Some(parent_sc) = parent_scope {
                        with_scope(parent_sc, || {
                            create_scope(|_| {
                                let view = builder(idx);
                                view.mount(self)
                            })
                        })
                    } else {
                        create_scope(|_| {
                            let view = builder(idx);
                            view.mount(self)
                        })
                    };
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
            // `needed` is strictly sorted (built from `settled_positions`) -> O(log V) lookup.
            if needed.binary_search(&key).is_err()
                && let Some(n) = self.node_mut(id)
                && let NodeContent::VirtualList(vl) = &mut n.content
                && let Some(cid) = vl.visible_slots.remove(&key)
            {
                to_remove.push(cid);
            }
        }
        let was_layout_dirty = self.layout_dirty;
        for cid in to_remove {
            self.remove_subtree_detached(cid);
        }
        self.layout_dirty = was_layout_dirty;

        let scroll_notify = self.node_mut(id).and_then(|n| {
            let cur_y = if let NodeContent::VirtualList(vl) = &mut n.content {
                vl.last_positions = settled_positions;
                let y = vl.state.estimated_scroll_y();
                if (vl.last_reported_scroll_y - y).abs() > 0.05 {
                    vl.last_reported_scroll_y = y;
                    Some(y)
                } else {
                    None
                }
            } else {
                None
            }?;
            let cb = n.rare.as_deref().and_then(|r| r.on_scroll_state.clone())?;
            Some((cb, cur_y))
        });
        if let Some((cb, y)) = scroll_notify {
            self.run_in_node_scope(id, || cb(crate::ScrollDirection::Idle, y));
        }
    }

    pub(super) fn position_virtual_list(&mut self, id: NodeId, origin: Point, padding: Edges) {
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
            let item_origin = Point::new(origin.x + padding.left, origin.y + padding.top + y);
            self.position_node(cid, item_origin, csize);
        }
    }
}
