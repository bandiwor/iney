//! `DisplayList` -> GPU instanced SDF/Kawase batch encoder.

use iney_math::{Corners, Rect, Transform2D};

use super::{GpuInstance, VulkanRenderer};
use crate::{DisplayList, QuadFill, RenderCmd};

impl VulkanRenderer {
    pub(super) fn encode_display_list(
        &mut self,
        list: &DisplayList,
    ) -> Vec<(usize, usize, Option<f32>)> {
        self.staged_instances.clear();
        let s = self.scale_factor;
        let full_clip = Rect::new(0.0, 0.0, self.width as f32, self.height as f32);
        let mut clip_stack = vec![(full_clip, Corners::ZERO)];
        let mut transform_stack = vec![Transform2D::IDENTITY];
        let mut opacity_stack = vec![1.0_f32];

        // Each batch is `(start_instance, count, Option<blur_radius_before_this_batch>)`.
        let mut batches: Vec<(usize, usize, Option<f32>)> = Vec::new();
        let mut batch_start = 0_usize;
        let mut pending_blur: Option<f32> = None;
        // Consecutive non-overlapping backdrop blurs with the same radius share one Kawase pass.
        let mut blur_group: Option<(f32, Vec<Rect>)> = None;

        for cmd in &list.commands {
            let (clip_rect, clip_corners) = *clip_stack.last().expect("clip");
            let transform = *transform_stack.last().expect("transform");
            let opacity = *opacity_stack.last().expect("opacity");
            let clip_arr = [
                clip_rect.x(),
                clip_rect.y(),
                clip_rect.width(),
                clip_rect.height(),
            ];
            let clip_c_arr = clip_corners.to_array();

            match *cmd {
                RenderCmd::PushClip { rect, corners } => {
                    let phys = transform.transform_rect_bbox(rect).scale(s);
                    clip_stack.push((clip_rect.intersection(phys), corners.scale(s)));
                }
                RenderCmd::PopClip => {
                    if clip_stack.len() > 1 {
                        clip_stack.pop();
                    }
                }
                RenderCmd::PushTransform(t) => transform_stack.push(transform.then(t)),
                RenderCmd::PopTransform => {
                    if transform_stack.len() > 1 {
                        transform_stack.pop();
                    }
                }
                RenderCmd::PushOpacity(a) => {
                    opacity_stack.push((opacity * a).clamp(0.0, 1.0));
                }
                RenderCmd::PopOpacity => {
                    if opacity_stack.len() > 1 {
                        opacity_stack.pop();
                    }
                }
                RenderCmd::Quad {
                    bounds,
                    corners,
                    fill,
                    border,
                } => {
                    let b = transform.transform_rect_bbox(bounds).scale(s);
                    let c = corners.scale(s).clamp_to_size(b.size);
                    let (border_color, border_width) = border
                        .and_then(|bid| list.border(bid))
                        .map_or((iney_math::Color::TRANSPARENT, 0.0), |bd| {
                            (bd.color, bd.width)
                        });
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
                                (
                                    1.0,
                                    g.color_start.to_linear_array(),
                                    g.color_end.to_linear_array(),
                                    [gs.x * s, gs.y * s, ge.x * s, ge.y * s],
                                )
                            } else {
                                (0.0, [0.0; 4], [0.0; 4], [0.0; 4])
                            }
                        }
                    };
                    blur_group = None;
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0,
                        color1,
                        uv_rect,
                        params: [kind, border_width * s, opacity, 0.0],
                    });
                }
                RenderCmd::Shadow(sh_id) => {
                    let Some(sh) = list.shadow(sh_id) else {
                        continue;
                    };
                    blur_group = None;
                    let shifted = Rect::new(
                        sh.bounds.x() + sh.offset.x,
                        sh.bounds.y() + sh.offset.y,
                        sh.bounds.width(),
                        sh.bounds.height(),
                    );
                    let b = transform.transform_rect_bbox(shifted).scale(s);
                    let c = sh.corners.scale(s).clamp_to_size(b.size);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0: sh.color.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [0.0; 4],
                        params: [2.0, sh.blur_radius * s, opacity, sh.spread * s],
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
                    blur_group = None;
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
                    let c = corners
                        .map_or(Corners::ZERO, |cid| list.corners(cid))
                        .scale(s)
                        .clamp_to_size(b.size);
                    let kind = if is_alpha_mask { 3.0 } else { 4.0 };
                    self.staged_instances.push(GpuInstance {
                        bounds: [bx, by, bw, bh],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
                        color0: tint.to_linear_array(),
                        color1: [0.0; 4],
                        uv_rect: [uv.x(), uv.y(), uv.width(), uv.height()],
                        params: [kind, 0.0, opacity, 0.0],
                    });
                }
                RenderCmd::BackdropBlur(blur) => {
                    let b = transform.transform_rect_bbox(blur.bounds).scale(s);
                    let c = blur.corners.scale(s).clamp_to_size(b.size);
                    let radius = (blur.radius * s * 0.5).clamp(1.0, 16.0);

                    let can_share_blur = blur_group.as_ref().is_some_and(|(r, rects)| {
                        (*r - radius).abs() <= 0.25
                            && rects.iter().all(|prev| prev.intersection(b).is_empty())
                    });
                    if let Some((_, rects)) = blur_group.as_mut().filter(|_| can_share_blur) {
                        rects.push(b);
                    } else {
                        // Flush instances before the blur pass so the Kawase shader samples them.
                        let count = self.staged_instances.len() - batch_start;
                        if count > 0 || pending_blur.is_some() {
                            batches.push((batch_start, count, pending_blur.take()));
                            batch_start = self.staged_instances.len();
                        }
                        pending_blur = Some(radius);
                        blur_group = Some((radius, vec![b]));
                    }

                    let inv_w = 1.0 / (self.width as f32);
                    let inv_h = 1.0 / (self.height as f32);
                    self.staged_instances.push(GpuInstance {
                        bounds: [b.x(), b.y(), b.width(), b.height()],
                        corners: c.to_array(),
                        clip_rect: clip_arr,
                        clip_corners: clip_c_arr,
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

        let tail = self.staged_instances.len() - batch_start;
        if tail > 0 || pending_blur.is_some() || batches.is_empty() {
            batches.push((batch_start, tail, pending_blur));
        }
        batches
    }
}
