//! Signed-distance-field (SDF) rounded rectangles, borders, and analytical Gaussian box shadows
//! for [`CpuCanvas`].

use iney_math::{Color, Corners, Point, Rect, Transform2D};

use crate::{BoxShadow, LinearGradient};

use super::effects::needs_rounded_clip;
use super::{ColorLuts, CpuCanvas, clip_pixel_bounds, color_luts, lin_f32_to_u16, lin16_to_srgb8};

struct SolidEdgeParams<'a> {
    width: usize,
    center: Point,
    half: (f32, f32),
    corners: Corners,
    bw: f32,
    has_border: bool,
    fill: Color,
    border_color: Color,
    sr: u32,
    sg: u32,
    sb: u32,
    br: u32,
    bg: u32,
    bb: u32,
    opacity: f32,
    luts: &'a ColorLuts,
}

impl CpuCanvas {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_quad(
        &mut self,
        quad_bounds: Rect,
        quad_corners: Corners,
        solid_fill: Option<Color>,
        grad_fill: Option<LinearGradient>,
        border_color: Color,
        border_width: f32,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let s = self.scale_factor;
        let bounds = transform.transform_rect_bbox(quad_bounds).scale(s);
        let corners = quad_corners.scale(s).clamp_to_size(bounds.size);
        let bw = border_width * s;

        let visible = bounds.intersection(clip_rect);
        if visible.is_empty() {
            return;
        }
        let Some((x0, y0, x1, y1)) = clip_pixel_bounds(visible, self.width, self.height) else {
            return;
        };

        let luts = color_luts();
        let has_clip_radius = needs_rounded_clip(visible, clip_rect, clip_corners);
        let max_r = corners.max_radius();
        let has_border = bw > 0.01 && solid_fill.is_some() && border_color.a > 0.001;

        // Ultra-fast flat-interior split for solid quads without rounded clip.
        if let Some(fill) = solid_fill
            && !has_clip_radius
        {
            let fill_alpha = (fill.a * opacity).clamp(0.0, 1.0);
            let sr = lin_f32_to_u16(fill.r);
            let sg = lin_f32_to_u16(fill.g);
            let sb = lin_f32_to_u16(fill.b);
            let sa = lin_f32_to_u16(fill_alpha);
            let opaque_srgb = [
                lin16_to_srgb8(luts, sr),
                lin16_to_srgb8(luts, sg),
                lin16_to_srgb8(luts, sb),
                255,
            ];

            // Axis-aligned integer-ish unrounded rectangle without border: pure scanline fast path!
            if max_r <= 0.01 && !has_border {
                let ix0 = (bounds.left().ceil() as i32).clamp(x0 as i32, x1 as i32) as usize;
                let iy0 = (bounds.top().ceil() as i32).clamp(y0 as i32, y1 as i32) as usize;
                let ix1 = (bounds.right().floor() as i32).clamp(x0 as i32, x1 as i32) as usize;
                let iy1 = (bounds.bottom().floor() as i32).clamp(y0 as i32, y1 as i32) as usize;
                if ix0 == x0 && iy0 == y0 && ix1 == x1 && iy1 == y1 {
                    for py in y0..y1 {
                        self.blend_span_solid(py, x0, x1, sr, sg, sb, sa, opaque_srgb, luts);
                    }
                    return;
                }
            }

            // General solid (possibly rounded/bordered) quad: split flat interior from edge/corner pixels!
            let inset = (max_r.max(bw) + 1.5).ceil();
            let in_left =
                ((bounds.left() + inset).ceil() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let in_right =
                ((bounds.right() - inset).floor() as i32).clamp(x0 as i32, x1 as i32) as usize;
            let in_top =
                ((bounds.top() + inset).ceil() as i32).clamp(y0 as i32, y1 as i32) as usize;
            let in_bottom =
                ((bounds.bottom() - inset).floor() as i32).clamp(y0 as i32, y1 as i32) as usize;

            let edge = SolidEdgeParams {
                width: self.width as usize,
                center: bounds.center(),
                half: (bounds.width() * 0.5, bounds.height() * 0.5),
                corners,
                bw,
                has_border,
                fill,
                border_color,
                sr,
                sg,
                sb,
                br: lin_f32_to_u16(border_color.r),
                bg: lin_f32_to_u16(border_color.g),
                bb: lin_f32_to_u16(border_color.b),
                opacity,
                luts,
            };

            for py in y0..y1 {
                let fy = (py as f32) + 0.5;
                let has_flat_mid = py >= in_top && py < in_bottom && in_left < in_right;
                if has_flat_mid {
                    // Left border/AA edge.
                    Self::draw_solid_edge_span(&mut self.rgba8, py, x0, in_left, fy, &edge);
                    // Flat interior (90%+ of card pixels): zero SDF / zero sqrt!
                    if fill_alpha > 0.0005 {
                        self.blend_span_solid(
                            py,
                            in_left,
                            in_right,
                            sr,
                            sg,
                            sb,
                            sa,
                            opaque_srgb,
                            luts,
                        );
                    }
                    // Right border/AA edge.
                    Self::draw_solid_edge_span(&mut self.rgba8, py, in_right, x1, fy, &edge);
                } else {
                    Self::draw_solid_edge_span(&mut self.rgba8, py, x0, x1, fy, &edge);
                }
            }
            return;
        }

        // Gradient fill path (delegated to `effects.rs`).
        if let Some(g) = grad_fill {
            self.draw_gradient_quad(
                bounds,
                corners,
                g,
                has_border,
                clip_rect,
                clip_corners,
                has_clip_radius,
                opacity,
                transform,
                x0,
                y0,
                x1,
                y1,
                luts,
            );
            return;
        }

        // Solid quad with rounded clip mask.
        let half = (bounds.width() * 0.5, bounds.height() * 0.5);
        let center = bounds.center();
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let w_usize = self.width as usize;

        let fill = solid_fill.unwrap_or(Color::TRANSPARENT);
        let sr = lin_f32_to_u16(fill.r);
        let sg = lin_f32_to_u16(fill.g);
        let sb = lin_f32_to_u16(fill.b);
        let br = lin_f32_to_u16(border_color.r);
        let bg = lin_f32_to_u16(border_color.g);
        let bb = lin_f32_to_u16(border_color.b);

        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = if has_clip_radius {
                    clip_coverage(fx, fy, clip_center, clip_half, clip_corners)
                } else {
                    1.0
                };
                if clip_cov <= 0.001 {
                    continue;
                }

                let dist = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
                let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
                if fill_cov <= 0.001 {
                    continue;
                }

                let base = (py * w_usize + px) * 4;
                if has_border {
                    let inner_cov = (0.5 - (dist + bw)).clamp(0.0, 1.0);
                    let border_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                    let fa = fill.a * inner_cov * clip_cov * opacity;
                    if fa > 0.0005 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            base,
                            sr,
                            sg,
                            sb,
                            lin_f32_to_u16(fa),
                            luts,
                        );
                    }
                    let ba = border_color.a * border_cov * clip_cov * opacity;
                    if ba > 0.0005 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            base,
                            br,
                            bg,
                            bb,
                            lin_f32_to_u16(ba),
                            luts,
                        );
                    }
                } else {
                    let a = fill.a * fill_cov * clip_cov * opacity;
                    if a > 0.0005 {
                        Self::blend_at_offset(
                            &mut self.rgba8,
                            base,
                            sr,
                            sg,
                            sb,
                            lin_f32_to_u16(a),
                            luts,
                        );
                    }
                }
            }
        }
    }

    #[inline]
    fn draw_solid_edge_span(
        rgba8: &mut [u8],
        py: usize,
        x0: usize,
        x1: usize,
        fy: f32,
        p: &SolidEdgeParams<'_>,
    ) {
        let dy = fy - p.center.y;
        let row_base = py * p.width;
        for px in x0..x1 {
            let fx = (px as f32) + 0.5;
            let dist = sd_rounded_box(fx - p.center.x, dy, p.half.0, p.half.1, p.corners);
            let fill_cov = (0.5 - dist).clamp(0.0, 1.0);
            if fill_cov <= 0.001 {
                continue;
            }
            let base = (row_base + px) * 4;
            if p.has_border {
                let inner_cov = (0.5 - (dist + p.bw)).clamp(0.0, 1.0);
                let border_cov = (fill_cov - inner_cov).clamp(0.0, 1.0);
                let fa = p.fill.a * inner_cov * p.opacity;
                if fa > 0.0005 {
                    Self::blend_at_offset(
                        rgba8,
                        base,
                        p.sr,
                        p.sg,
                        p.sb,
                        lin_f32_to_u16(fa),
                        p.luts,
                    );
                }
                let ba = p.border_color.a * border_cov * p.opacity;
                if ba > 0.0005 {
                    Self::blend_at_offset(
                        rgba8,
                        base,
                        p.br,
                        p.bg,
                        p.bb,
                        lin_f32_to_u16(ba),
                        p.luts,
                    );
                }
            } else {
                let a = p.fill.a * fill_cov * p.opacity;
                if a > 0.0005 {
                    Self::blend_at_offset(rgba8, base, p.sr, p.sg, p.sb, lin_f32_to_u16(a), p.luts);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_shadow(
        &mut self,
        shadow: BoxShadow,
        occluder: Option<(usize, usize, usize, usize)>,
        clip_rect: Rect,
        clip_corners: Corners,
        opacity: f32,
        transform: Transform2D,
    ) {
        let s = self.scale_factor;
        let shifted = Rect::new(
            shadow.bounds.x() + shadow.offset.x,
            shadow.bounds.y() + shadow.offset.y,
            shadow.bounds.width(),
            shadow.bounds.height(),
        );
        let bounds = transform.transform_rect_bbox(shifted).scale(s);
        let blur = (shadow.blur_radius * s).max(0.5);
        let spread = shadow.spread * s;
        let corners = shadow.corners.scale(s).clamp_to_size(bounds.size);

        let pad = blur * 2.5 + spread.abs() + 2.0;
        let expanded = Rect::new(
            bounds.x() - pad,
            bounds.y() - pad,
            bounds.width() + pad * 2.0,
            bounds.height() + pad * 2.0,
        );
        let visible = expanded.intersection(clip_rect);
        if visible.is_empty() {
            return;
        }
        let Some((x0, y0, x1, y1)) = clip_pixel_bounds(visible, self.width, self.height) else {
            return;
        };

        let luts = color_luts();
        let half = (
            bounds.width() * 0.5 + spread,
            bounds.height() * 0.5 + spread,
        );
        let center = bounds.center();
        let has_clip_radius = needs_rounded_clip(visible, clip_rect, clip_corners);
        let clip_half = (clip_rect.width() * 0.5, clip_rect.height() * 0.5);
        let clip_center = clip_rect.center();
        let inv_sigma_sqrt2 = 1.0 / (blur * 0.5 * core::f32::consts::SQRT_2);

        let sr = lin_f32_to_u16(shadow.color.r);
        let sg = lin_f32_to_u16(shadow.color.g);
        let sb = lin_f32_to_u16(shadow.color.b);
        let base_a = shadow.color.a * opacity;
        let full_sa = lin_f32_to_u16(base_a);
        let opaque_srgb = [
            lin16_to_srgb8(luts, sr),
            lin16_to_srgb8(luts, sg),
            lin16_to_srgb8(luts, sb),
            255,
        ];

        let w_usize = self.width as usize;

        // Fast separable straight-edge + corner decomposition (zero rounded clip):
        // Away from the 4 corners, shadow distance depends ONLY on X (left/right edges) or ONLY on Y
        // (top/bottom edges), cutting `sd_rounded_box + erf_approx` evaluations by ~15-20x!
        if !has_clip_radius {
            let max_r = corners.max_radius();
            let edge_inset = (max_r + 1.0).ceil();
            let c_left = ((center.x - half.0 + edge_inset).ceil() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let c_right = ((center.x + half.0 - edge_inset).floor() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let c_top = ((center.y - half.1 + edge_inset).ceil() as i32).clamp(y0 as i32, y1 as i32)
                as usize;
            let c_bottom = ((center.y + half.1 - edge_inset).floor() as i32)
                .clamp(y0 as i32, y1 as i32) as usize;

            let flat_inset = max_r + blur * 2.2;
            let f_left = ((center.x - half.0 + flat_inset).ceil() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let f_right = ((center.x + half.0 - flat_inset).floor() as i32)
                .clamp(x0 as i32, x1 as i32) as usize;
            let f_top = ((center.y - half.1 + flat_inset).ceil() as i32).clamp(y0 as i32, y1 as i32)
                as usize;
            let f_bottom = ((center.y + half.1 - flat_inset).floor() as i32)
                .clamp(y0 as i32, y1 as i32) as usize;

            // Precompute 1D left/right edge alpha profile ONCE for all middle rows (`c_top..c_bottom`).
            let has_mid_band = c_left < c_right && c_top < c_bottom;
            let mid_left_end = if f_left < f_right {
                f_left
            } else {
                x0 + (x1 - x0) / 2
            };
            let mid_right_start = if f_left < f_right {
                f_right
            } else {
                mid_left_end
            };
            if has_mid_band {
                self.shadow_edge_l.clear();
                for px in x0..mid_left_end {
                    let dist = ((px as f32) + 0.5 - center.x).abs() - half.0;
                    let alpha = (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                    self.shadow_edge_l.push(lin_f32_to_u16(base_a * alpha));
                }
                self.shadow_edge_r.clear();
                for px in mid_right_start..x1 {
                    let dist = ((px as f32) + 0.5 - center.x).abs() - half.0;
                    let alpha = (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                    self.shadow_edge_r.push(lin_f32_to_u16(base_a * alpha));
                }
            }

            let blend_unoccluded_span =
                |canvas: &mut Self, py: usize, sx0: usize, sx1: usize, sa: u32| {
                    if sx0 >= sx1 || sa <= 32 {
                        return;
                    }
                    if let Some((ox0, oy0, ox1, oy1)) = occluder
                        && py >= oy0
                        && py < oy1
                    {
                        if sx0 < ox0 {
                            canvas.blend_span_solid(
                                py,
                                sx0,
                                sx1.min(ox0),
                                sr,
                                sg,
                                sb,
                                sa,
                                opaque_srgb,
                                luts,
                            );
                        }
                        if sx1 > ox1 {
                            canvas.blend_span_solid(
                                py,
                                sx0.max(ox1),
                                sx1,
                                sr,
                                sg,
                                sb,
                                sa,
                                opaque_srgb,
                                luts,
                            );
                        }
                        return;
                    }
                    canvas.blend_span_solid(py, sx0, sx1, sr, sg, sb, sa, opaque_srgb, luts);
                };

            for py in y0..y1 {
                let fy = (py as f32) + 0.5;
                let dy = fy - center.y;
                let row_base = py * w_usize;
                let row_occ = occluder.filter(|&(_, oy0, _, oy1)| py >= oy0 && py < oy1);

                if has_mid_band && py >= c_top && py < c_bottom {
                    let in_flat_y = py >= f_top && py < f_bottom;
                    let y_alpha = if in_flat_y {
                        1.0
                    } else {
                        let d_y = dy.abs() - half.1;
                        (0.5 - 0.5 * erf_approx(d_y * inv_sigma_sqrt2)).clamp(0.0, 1.0)
                    };
                    let y_scale = lin_f32_to_u16(y_alpha);

                    for (i, px) in (x0..mid_left_end).enumerate() {
                        if let Some((ox0, _, ox1, _)) = row_occ
                            && px >= ox0
                            && px < ox1
                        {
                            continue;
                        }
                        let mut sa = self.shadow_edge_l[i];
                        if !in_flat_y {
                            sa = (sa * y_scale + 32768) >> 16;
                        }
                        if sa > 32 {
                            Self::blend_at_offset(
                                &mut self.rgba8,
                                (row_base + px) * 4,
                                sr,
                                sg,
                                sb,
                                sa,
                                luts,
                            );
                        }
                    }

                    if mid_left_end < mid_right_start {
                        let mid_sa = if in_flat_y {
                            full_sa
                        } else {
                            lin_f32_to_u16(base_a * y_alpha)
                        };
                        blend_unoccluded_span(self, py, mid_left_end, mid_right_start, mid_sa);
                    }

                    for (i, px) in (mid_right_start..x1).enumerate() {
                        if let Some((ox0, _, ox1, _)) = row_occ
                            && px >= ox0
                            && px < ox1
                        {
                            continue;
                        }
                        let mut sa = self.shadow_edge_r[i];
                        if !in_flat_y {
                            sa = (sa * y_scale + 32768) >> 16;
                        }
                        if sa > 32 {
                            Self::blend_at_offset(
                                &mut self.rgba8,
                                (row_base + px) * 4,
                                sr,
                                sg,
                                sb,
                                sa,
                                luts,
                            );
                        }
                    }
                } else {
                    let straight_sa = if c_left < c_right {
                        let d_y = dy.abs() - half.1;
                        let alpha = (0.5 - 0.5 * erf_approx(d_y * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                        lin_f32_to_u16(base_a * alpha)
                    } else {
                        0
                    };
                    if c_left < c_right {
                        blend_unoccluded_span(self, py, c_left, c_right, straight_sa);
                    }
                    let corner_ranges = if c_left < c_right {
                        [(x0, c_left), (c_right, x1)]
                    } else {
                        [(x0, x1), (x1, x1)]
                    };
                    for (rx0, rx1) in corner_ranges {
                        for px in rx0..rx1 {
                            if let Some((ox0, _, ox1, _)) = row_occ
                                && px >= ox0
                                && px < ox1
                            {
                                continue;
                            }
                            let fx = (px as f32) + 0.5;
                            let dist = sd_rounded_box(fx - center.x, dy, half.0, half.1, corners);
                            let alpha =
                                (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                            let a = base_a * alpha;
                            if a > 0.0005 {
                                Self::blend_at_offset(
                                    &mut self.rgba8,
                                    (row_base + px) * 4,
                                    sr,
                                    sg,
                                    sb,
                                    lin_f32_to_u16(a),
                                    luts,
                                );
                            }
                        }
                    }
                }
            }
            return;
        }

        // General rounded-clip shadow path.
        for py in y0..y1 {
            let fy = (py as f32) + 0.5;
            let dy = fy - center.y;
            let row_base = py * w_usize;
            for px in x0..x1 {
                let fx = (px as f32) + 0.5;
                let clip_cov = clip_coverage(fx, fy, clip_center, clip_half, clip_corners);
                if clip_cov <= 0.001 {
                    continue;
                }
                let dist = sd_rounded_box(fx - center.x, dy, half.0, half.1, corners);
                let alpha = (0.5 - 0.5 * erf_approx(dist * inv_sigma_sqrt2)).clamp(0.0, 1.0);
                let a = base_a * alpha * clip_cov;
                if a > 0.0005 {
                    Self::blend_at_offset(
                        &mut self.rgba8,
                        (row_base + px) * 4,
                        sr,
                        sg,
                        sb,
                        lin_f32_to_u16(a),
                        luts,
                    );
                }
            }
        }
    }
}

#[inline]
pub(super) fn sd_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: Corners) -> f32 {
    let rad = if px > 0.0 {
        if py > 0.0 {
            r.bottom_right
        } else {
            r.top_right
        }
    } else if py > 0.0 {
        r.bottom_left
    } else {
        r.top_left
    };
    let qx = px.abs() - hx + rad;
    let qy = py.abs() - hy + rad;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    qx.max(qy).min(0.0) + (ox * ox + oy * oy).sqrt() - rad
}

#[inline]
pub(super) fn clip_coverage(
    fx: f32,
    fy: f32,
    center: Point,
    half: (f32, f32),
    corners: Corners,
) -> f32 {
    if corners.max_radius() <= 0.01 {
        return 1.0;
    }
    let d = sd_rounded_box(fx - center.x, fy - center.y, half.0, half.1, corners);
    (0.5 - d).clamp(0.0, 1.0)
}

#[inline]
fn erf_approx(x: f32) -> f32 {
    let s = x.signum();
    let a = x.abs();
    let t = 1.0 + (0.278_393 + (0.230_389 + 0.078_108 * (a * a)) * a) * a;
    let t2 = t * t;
    s - s / (t2 * t2)
}
