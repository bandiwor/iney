//! Top-layer overlay layout (`ModalDialog` centering and viewport-aware anchor-positioned `Popover`).

use iney_math::{Point, Rect, Size};
use iney_text::TextEngine;

use super::super::Scene;
use crate::style::{AnchorPlacement, OverlayKind};
use crate::{BoxConstraints, NodeId};

impl Scene {
    /// Top-layer overlay layout: `ModalDialog` (centered) & Popover (anchor-positioned + auto-flip).
    pub(super) fn layout_overlay(&mut self, id: NodeId, text_engine: &mut TextEngine) {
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
