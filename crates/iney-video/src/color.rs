//! Fast BT.709 / BT.2020 planar NV12 -> RGBA8 color conversion for CPU fallback & testing,
//! plus a smooth animated NV12 test-stream generator for zero-asset verification.

use iney_render::YcbcrMatrix;

const Y_SCALE: i32 = 1192; // (255 / 219) * 1024

/// Converts a semi-planar 8-bit NV12 frame (`Y` plane + interleaved `UV` 4:2:0 plane)
/// into tight RGBA8 pixels using 10-bit fixed-point BT.709 / BT.2020 / BT.601 studio-range math.
pub fn nv12_to_rgba8(
    width: u32,
    height: u32,
    y_plane: &[u8],
    uv_plane: &[u8],
    matrix: YcbcrMatrix,
    out_rgba: &mut Vec<u8>,
) {
    let width_px = width as usize;
    let height_px = height as usize;
    out_rgba.resize(width_px * height_px * 4, 255);
    if width_px == 0 || height_px == 0 {
        return;
    }

    // Studio-range Y [16..235], Cb/Cr [16..240] -> sRGB [0..255] in Q10 fixed-point (* 1024),
    // with `(255 / 224) ≈ 291 / 256` pre-folded into the chroma coefficients.
    let (rv, gu, gv, bu): (i32, i32, i32, i32) = match matrix {
        YcbcrMatrix::Bt709 => (1836, -218, -546, 2163),
        YcbcrMatrix::Bt2020 => (1719, -192, -666, 2193),
        YcbcrMatrix::Bt601 => (1634, -401, -833, 2066),
    };
    let (chroma_r, chroma_g_blue, chroma_g_red, chroma_b) =
        (rv * 291, gu * 291, gv * 291, bu * 291);

    let uv_stride = width_px.div_ceil(2) * 2;
    let out_pixels = out_rgba.as_chunks_mut::<4>().0;
    let full_y = y_plane.len() >= width_px * height_px;
    let full_uv = uv_plane.len() >= height_px.div_ceil(2) * uv_stride;

    // Fast path: process native 4:2:0 2x2 luma/chroma blocks with zipped slices so LLVM
    // eliminates bounds checks, auto-vectorizes cleanly, and computes chroma terms once per 4 pixels.
    if full_y && full_uv && width_px.is_multiple_of(2) && height_px.is_multiple_of(2) {
        let pair_cols = width_px / 2;
        for row_pair in 0..(height_px / 2) {
            let y0_off = (row_pair * 2) * width_px;
            let y1_off = y0_off + width_px;
            let uv_off = row_pair * uv_stride;

            let y0_pairs = &y_plane[y0_off..y0_off + width_px].as_chunks::<2>().0[..pair_cols];
            let y1_pairs = &y_plane[y1_off..y1_off + width_px].as_chunks::<2>().0[..pair_cols];
            let uv_pairs = &uv_plane[uv_off..uv_off + uv_stride].as_chunks::<2>().0[..pair_cols];
            let (dst0, dst1) = out_pixels[y0_off..y0_off + width_px * 2].split_at_mut(width_px);
            let dst0_pairs = &mut dst0.as_chunks_mut::<2>().0[..pair_cols];
            let dst1_pairs = &mut dst1.as_chunks_mut::<2>().0[..pair_cols];

            for ((((&[u, v], &[y00, y01]), &[y10, y11]), d0), d1) in uv_pairs
                .iter()
                .zip(y0_pairs.iter())
                .zip(y1_pairs.iter())
                .zip(dst0_pairs.iter_mut())
                .zip(dst1_pairs.iter_mut())
            {
                let cb = i32::from(u) - 128;
                let cr = i32::from(v) - 128;
                let r_add = ((chroma_r * cr) >> 8) + 512;
                let g_add = ((chroma_g_blue * cb + chroma_g_red * cr) >> 8) + 512;
                let b_add = ((chroma_b * cb) >> 8) + 512;

                let l00 = (i32::from(y00) - 16).max(0) * Y_SCALE;
                let l01 = (i32::from(y01) - 16).max(0) * Y_SCALE;
                *d0 = [
                    [
                        ((l00 + r_add) >> 10).clamp(0, 255) as u8,
                        ((l00 + g_add) >> 10).clamp(0, 255) as u8,
                        ((l00 + b_add) >> 10).clamp(0, 255) as u8,
                        255,
                    ],
                    [
                        ((l01 + r_add) >> 10).clamp(0, 255) as u8,
                        ((l01 + g_add) >> 10).clamp(0, 255) as u8,
                        ((l01 + b_add) >> 10).clamp(0, 255) as u8,
                        255,
                    ],
                ];

                let l10 = (i32::from(y10) - 16).max(0) * Y_SCALE;
                let l11 = (i32::from(y11) - 16).max(0) * Y_SCALE;
                *d1 = [
                    [
                        ((l10 + r_add) >> 10).clamp(0, 255) as u8,
                        ((l10 + g_add) >> 10).clamp(0, 255) as u8,
                        ((l10 + b_add) >> 10).clamp(0, 255) as u8,
                        255,
                    ],
                    [
                        ((l11 + r_add) >> 10).clamp(0, 255) as u8,
                        ((l11 + g_add) >> 10).clamp(0, 255) as u8,
                        ((l11 + b_add) >> 10).clamp(0, 255) as u8,
                        255,
                    ],
                ];
            }
        }
        return;
    }

    for row in 0..height_px {
        let luma_row = row * width_px;
        let chroma_row = (row / 2) * uv_stride;
        let y_slice = y_plane.get(luma_row..luma_row + width_px);
        let uv_slice = uv_plane.get(chroma_row..chroma_row + uv_stride);
        let dst_row = &mut out_pixels[luma_row..luma_row + width_px];

        if let (Some(ys), Some(uvs)) = (y_slice, uv_slice) {
            for (col, dst_px) in dst_row.iter_mut().enumerate() {
                let luma = (i32::from(ys[col]) - 16).max(0) * Y_SCALE;
                let ci = col & !1;
                let cb = i32::from(uvs[ci]) - 128;
                let cr = i32::from(uvs[ci + 1]) - 128;

                let red = (luma + ((chroma_r * cr) >> 8) + 512) >> 10;
                let green = (luma + ((chroma_g_blue * cb + chroma_g_red * cr) >> 8) + 512) >> 10;
                let blue = (luma + ((chroma_b * cb) >> 8) + 512) >> 10;
                *dst_px = [
                    red.clamp(0, 255) as u8,
                    green.clamp(0, 255) as u8,
                    blue.clamp(0, 255) as u8,
                    255,
                ];
            }
        } else {
            for (col, dst_px) in dst_row.iter_mut().enumerate() {
                let yb = i32::from(*y_plane.get(luma_row + col).unwrap_or(&16));
                let ci = chroma_row + (col & !1);
                let cb = i32::from(*uv_plane.get(ci).unwrap_or(&128)) - 128;
                let cr = i32::from(*uv_plane.get(ci + 1).unwrap_or(&128)) - 128;
                let luma = (yb - 16).max(0) * Y_SCALE;
                let red = (luma + ((chroma_r * cr) >> 8) + 512) >> 10;
                let green = (luma + ((chroma_g_blue * cb + chroma_g_red * cr) >> 8) + 512) >> 10;
                let blue = (luma + ((chroma_b * cb) >> 8) + 512) >> 10;
                *dst_px = [
                    red.clamp(0, 255) as u8,
                    green.clamp(0, 255) as u8,
                    blue.clamp(0, 255) as u8,
                    255,
                ];
            }
        }
    }
}

/// Generates a smooth, color-calibrated animated NV12 (BT.709) video frame at timestamp `time_sec`
/// using precomputed 1D wave tables (`O(w + h)` trig instead of `O(w * h)`).
pub fn generate_animated_nv12_frame(width: u32, height: u32, time_sec: f32) -> (Vec<u8>, Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    let uv_w = w.div_ceil(2);
    let uv_h = h.div_ceil(2);
    let mut y_plane = vec![16_u8; w * h];
    let mut uv_plane = vec![128_u8; uv_w * 2 * uv_h];

    let bar_x = ((time_sec * 220.0) as usize) % w.max(1);
    let bar_lo = bar_x.saturating_sub(3);
    let bar_hi = (bar_x + 4).min(w);
    let phase = time_sec * 2.2;
    let inv_w = 1.0 / (w.max(1) as f32);
    let inv_h = 1.0 / (h.max(1) as f32);

    // Pre-scale `wave = 0.25 * (wx + wy) + 0.5`, `luma = 36 + 155 * wave = 113.5 + 38.75*wx + 38.75*wy`
    // (strictly within [36..191], eliminating per-pixel branching and clamping).
    let x_scaled: Vec<f32> = (0..w)
        .map(|x| ((x as f32) * inv_w * 6.0 + phase).sin() * 38.75)
        .collect();
    let y_base: Vec<f32> = (0..h)
        .map(|y| 113.5 + ((y as f32) * inv_h * 4.5 - phase * 0.7).cos() * 38.75)
        .collect();

    for (row, &row_base) in y_plane.chunks_exact_mut(w).zip(y_base.iter()) {
        for (&xs, dst) in x_scaled.iter().zip(row.iter_mut()) {
            *dst = (row_base + xs) as u8;
        }
        if bar_lo < bar_hi {
            row[bar_lo..bar_hi].fill(228);
        }
    }

    let chroma_inv_cols = 1.0 / (uv_w.max(1) as f32);
    let chroma_inv_rows = 1.0 / (uv_h.max(1) as f32);
    let u_row: Vec<u8> = (0..uv_w)
        .map(|cx| {
            let nx = (cx as f32) * chroma_inv_cols;
            (128.0 + (nx * 4.0 + phase * 0.6).cos() * 58.0).clamp(16.0, 240.0) as u8
        })
        .collect();
    for (cy, row) in uv_plane.chunks_exact_mut(uv_w * 2).enumerate() {
        let ny = (cy as f32) * chroma_inv_rows;
        let v_byte = (128.0 + (ny * 4.0 - phase * 0.8).sin() * 58.0).clamp(16.0, 240.0) as u8;
        for (&u_byte, pair) in u_row.iter().zip(row.as_chunks_mut::<2>().0.iter_mut()) {
            *pair = [u_byte, v_byte];
        }
    }

    (y_plane, uv_plane)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nv12_bt709_converts_neutral_and_animated_frames_cleanly() {
        // Pure neutral white (Y=235, U=128, V=128) -> (255, 255, 255, 255)
        let y = vec![235_u8; 4 * 4];
        let uv = vec![128_u8; 4 * 2];
        let mut rgba = Vec::new();
        nv12_to_rgba8(4, 4, &y, &uv, YcbcrMatrix::Bt709, &mut rgba);
        assert_eq!(&rgba[0..4], &[255, 255, 255, 255]);

        let (ay, auv) = generate_animated_nv12_frame(64, 36, 0.5);
        nv12_to_rgba8(64, 36, &ay, &auv, YcbcrMatrix::Bt709, &mut rgba);
        assert_eq!(rgba.len(), 64 * 36 * 4);
    }
}
