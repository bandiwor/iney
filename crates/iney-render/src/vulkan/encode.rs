//! `DisplayList` -> GPU instanced SDF/Kawase batch encoder with viewport/clip culling
//! and zero per-frame heap allocations.

use iney_math::{Corners, Edges, OptF32, Rect, Transform2D};

use super::{GpuInstance, VulkanRenderer};
use crate::{DisplayList, QuadFill, RenderCmd};

/// Returns `Corners::ZERO` when `vis` lies strictly inside the sharp central cross of `clip_rect`
/// (away from all 4 rounded clip corners), allowing the shader to take the warp-uniform zero-`sqrt`
/// clip fast path.
#[inline]
fn effective_clip_corners(vis: Rect, clip_rect: Rect, clip_corners: Corners) -> [f32; 4] {
    let max_r = clip_corners.max_radius();
    if max_r <= 0.01 {
        return [0.0; 4];
    }
    let margin = max_r + 1.0;
    let in_horiz_strip =
        vis.left() >= clip_rect.left() + margin && vis.right() <= clip_rect.right() - margin;
    let in_vert_strip =
        vis.top() >= clip_rect.top() + margin && vis.bottom() <= clip_rect.bottom() - margin;
    if in_horiz_strip || in_vert_strip {
        [0.0; 4]
    } else {
        clip_corners.to_array()
    }
}

impl VulkanRenderer {
    pub(super) fn encode_display_list(&mut self, list: &DisplayList) {
        self.staged_instances.clear();
        self.clip_stack.clear();
        self.transform_stack.clear();
        self.opacity_stack.clear();
        self.batches.clear();
        self.blur_group_rects.clear();

        let s = self.scale_factor;
        let full_clip = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        self.clip_stack.push((full_clip, Corners::ZERO));
        self.transform_stack.push(Transform2D::IDENTITY);
        self.opacity_stack.push(1.0_f32);

        // Each batch is `(start_instance, count, OptF32 blur_radius_before_this_batch)`.
        let mut batch_start = 0_u32;
        let mut pending_blur = OptF32::NONE;
        // Consecutive non-overlapping backdrop blurs with the same radius share one Kawase pass.
        let mut blur_group_radius: Option<f32> = None;
        // Cache last glyph luminance -> stem gamma across runs of identically colored glyphs.
        let mut last_glyph_lum_bits = u32::MAX;
        let mut last_glyph_gamma = 1.0_f32;

        for cmd in &list.commands {
            let (clip_rect, clip_corners) = *self.clip_stack.last().expect("clip");
            let transform = *self.transform_stack.last().expect("transform");
            let opacity = *self.opacity_stack.last().expect("opacity");

            match *cmd {
                RenderCmd::PushClip { rect, corners } => {
                    let phys = transform.transform_rect_bbox(rect).scale(s);
                    self.clip_stack
                        .push((clip_rect.intersection(phys), corners.scale(s)));
                }
                RenderCmd::PopClip => {
                    if self.clip_stack.len() > 1 {
                        self.clip_stack.pop();
                    }
                }
                RenderCmd::PushTransform(t) => self.transform_stack.push(transform.then(t)),
                RenderCmd::PopTransform => {
                    if self.transform_stack.len() > 1 {
                        self.transform_stack.pop();
                    }
                }
                RenderCmd::PushOpacity(a) => {
                    self.opacity_stack.push((opacity * a).clamp(0.0, 1.0));
                }
                RenderCmd::PopOpacity => {
                    if self.opacity_stack.len() > 1 {
                        self.opacity_stack.pop();
                    }
                }
                RenderCmd::Quad {
                    bounds,
                    corners,
                    fill,
                    border,
                } => {
                    if opacity <= 0.001 || clip_rect.is_empty() {
                        continue;
                    }
                    let b = transform.transform_rect_bbox(bounds).scale(s);
                    let vis_rect = b.outset(Edges::all(1.0));
                    if b.is_empty() || !vis_rect.intersects(clip_rect) {
                        continue;
                    }
                    let (border_color, border_width) = border
                        .and_then(|bid| list.border(bid))
                        .map_or((iney_math::Color::TRANSPARENT, 0.0), |bd| {
                            (bd.color, bd.width)
                        });
                    if let QuadFill::Solid(col) = fill
                        && col.a <= 0.001
                        && border_width <= 0.01
                    {
                        continue;
                    }
                    let c = corners.scale(s).clamp_to_size(b.size);
                    let (kind, color0, color1, uv_rect) = match fill {
                        QuadFill::Solid(col) => (
                            0.0,
                            col.to_linear_array(),
                            border_color.to_linear_array(),
                            [0.0; 4],
                        ),
                        QuadFill::Gradient(gid) => {
                            if let Some(g) = list.gradient(gid) {
                                let gs = transform.transform_point(g.start);
                                let ge = transform.transform_point(g.end);
                                let sx = gs.x * s;
                                let sy = gs.y * s;
                                let dx = ge.x * s - sx;
                                let dy = ge.y * s - sy;
                                let inv_denom = 1.0 / (dx * dx + dy * dy).max(1e-5);
                                let lab0 = g.color_start.to_oklab();
                                let lab1 = g.color_end.to_oklab();
                                (
                                    1.0,
                                    [lab0.l, lab0.a, lab0.b, lab0.alpha],
                                    [lab1.l, lab1.a, lab1.b, lab1.alpha],
                                    [sx, sy, dx * inv_denom, dy * inv_denom],
                                )
                            } else {
                                continue;
                            }
                        }
                    };
                    blur_group_radius = None;
                    let eff_clip = effective_clip_corners(vis_rect, clip_rect, clip_corners);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: [
                            clip_rect.x(),
                            clip_rect.y(),
                            clip_rect.width(),
                            clip_rect.height(),
                        ],
                        clip_corners: eff_clip,
                        color0,
                        color1,
                        uv_rect,
                        params: [kind, border_width * s, opacity, 0.0],
                    });
                }
                RenderCmd::Shadow(sh_id) => {
                    if opacity <= 0.001 || clip_rect.is_empty() {
                        continue;
                    }
                    let Some(sh) = list.shadow(sh_id) else {
                        continue;
                    };
                    if sh.color.a <= 0.001 {
                        continue;
                    }
                    let shifted = Rect::new(
                        sh.bounds.x() + sh.offset.x,
                        sh.bounds.y() + sh.offset.y,
                        sh.bounds.width(),
                        sh.bounds.height(),
                    );
                    let b = transform.transform_rect_bbox(shifted).scale(s);
                    let blur_px = sh.blur_radius * s;
                    let spread_px = sh.spread * s;
                    let pad = blur_px * 2.5 + spread_px.abs() + 2.0;
                    let vis_rect = b.outset(Edges::all(pad));
                    if !vis_rect.intersects(clip_rect) {
                        continue;
                    }
                    blur_group_radius = None;
                    let c = sh.corners.scale(s).clamp_to_size(b.size);
                    let inv_sigma_sqrt2 = 1.0 / (blur_px.max(0.5) * 0.5 * std::f32::consts::SQRT_2);
                    let eff_clip = effective_clip_corners(vis_rect, clip_rect, clip_corners);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: [
                            clip_rect.x(),
                            clip_rect.y(),
                            clip_rect.width(),
                            clip_rect.height(),
                        ],
                        clip_corners: eff_clip,
                        color0: sh.color.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [inv_sigma_sqrt2, 0.0, 0.0, 0.0],
                        params: [2.0, blur_px, opacity, spread_px],
                    });
                }
                RenderCmd::TexturedQuad {
                    bounds,
                    uv,
                    tint,
                    corners,
                    is_alpha_mask,
                    ..
                } => {
                    if opacity <= 0.001 || clip_rect.is_empty() || tint.a <= 0.001 {
                        continue;
                    }
                    let b = transform.transform_rect_bbox(bounds).scale(s);
                    let (bx, by, bw, bh) = if is_alpha_mask {
                        (
                            b.x().round(),
                            b.y().round(),
                            b.width().round(),
                            b.height().round(),
                        )
                    } else {
                        (b.x(), b.y(), b.width(), b.height())
                    };
                    if bw <= 0.0 || bh <= 0.0 {
                        continue;
                    }
                    let vis_rect = if is_alpha_mask {
                        Rect::new(bx, by, bw, bh)
                    } else {
                        Rect::new(bx, by, bw, bh).outset(Edges::all(1.0))
                    };
                    if !vis_rect.intersects(clip_rect) {
                        continue;
                    }
                    blur_group_radius = None;
                    let c = if is_alpha_mask {
                        Corners::ZERO
                    } else {
                        corners
                            .map_or(Corners::ZERO, |cid| list.corners(cid))
                            .scale(s)
                            .clamp_to_size(b.size)
                    };
                    let color0 = tint.to_linear_array();
                    // Precompute perceptual stem contrast gamma with a 1-slot luminance cache
                    // (eliminates thousands of redundant `powf` calls per frame across text runs).
                    let (kind, param_y) = if is_alpha_mask {
                        let lum = (color0[0] * 0.2126 + color0[1] * 0.7152 + color0[2] * 0.0722)
                            .clamp(0.0, 1.0);
                        let lum_bits = lum.to_bits();
                        if lum_bits != last_glyph_lum_bits {
                            last_glyph_lum_bits = lum_bits;
                            last_glyph_gamma = 0.58 + (1.85 - 0.58) * lum.powf(1.0 / 2.2);
                        }
                        (3.0, last_glyph_gamma)
                    } else {
                        (4.0, 0.0)
                    };
                    let eff_clip = effective_clip_corners(vis_rect, clip_rect, clip_corners);
                    self.staged_instances.push(GpuInstance {
                        bounds: [bx, by, bw, bh],
                        corners: c.to_array(),
                        clip_rect: [
                            clip_rect.x(),
                            clip_rect.y(),
                            clip_rect.width(),
                            clip_rect.height(),
                        ],
                        clip_corners: eff_clip,
                        color0,
                        color1: [0.0; 4],
                        uv_rect: [uv.x(), uv.y(), uv.width(), uv.height()],
                        params: [kind, param_y, opacity, 0.0],
                    });
                }
                RenderCmd::BackdropBlur(blur) => {
                    if opacity <= 0.001 || clip_rect.is_empty() {
                        continue;
                    }
                    let b = transform.transform_rect_bbox(blur.bounds).scale(s);
                    let vis_rect = b.outset(Edges::all(1.0));
                    if b.is_empty() || !vis_rect.intersects(clip_rect) {
                        continue;
                    }
                    let c = blur.corners.scale(s).clamp_to_size(b.size);
                    let radius = (blur.radius * s * 0.5).clamp(1.0, 16.0);

                    let can_share_blur = blur_group_radius.is_some_and(|r| {
                        (r - radius).abs() <= 0.25
                            && self.blur_group_rects.iter().all(|prev| !prev.intersects(b))
                    });
                    if can_share_blur {
                        self.blur_group_rects.push(b);
                    } else {
                        // Flush instances before the blur pass so the Kawase shader samples them.
                        let staged_len = u32::try_from(self.staged_instances.len())
                            .expect("staged GPU instance count fits in u32");
                        let count = staged_len - batch_start;
                        if count > 0 || pending_blur.is_some() {
                            self.batches.push((
                                batch_start,
                                count,
                                std::mem::replace(&mut pending_blur, OptF32::NONE),
                            ));
                            batch_start = staged_len;
                        }
                        pending_blur = OptF32::some(radius);
                        blur_group_radius = Some(radius);
                        self.blur_group_rects.clear();
                        self.blur_group_rects.push(b);
                    }

                    let inv_w = 1.0 / (self.width as f32);
                    let inv_h = 1.0 / (self.height as f32);
                    let eff_clip = effective_clip_corners(vis_rect, clip_rect, clip_corners);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: [
                            clip_rect.x(),
                            clip_rect.y(),
                            clip_rect.width(),
                            clip_rect.height(),
                        ],
                        clip_corners: eff_clip,
                        color0: blur.tint.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [
                            b.x() * inv_w,
                            b.y() * inv_h,
                            b.width() * inv_w,
                            b.height() * inv_h,
                        ],
                        params: [5.0, blur.radius * s, opacity, 0.0],
                    });
                }
                RenderCmd::ExternalVideo { .. } | RenderCmd::CustomShader(_) => {}
            }
        }

        let staged_len = u32::try_from(self.staged_instances.len())
            .expect("staged GPU instance count fits in u32");
        let tail = staged_len - batch_start;
        if tail > 0 || pending_blur.is_some() || self.batches.is_empty() {
            self.batches.push((batch_start, tail, pending_blur));
        }
    }
}
