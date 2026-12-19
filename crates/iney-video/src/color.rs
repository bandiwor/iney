//! Fast BT.709 / BT.2020 planar NV12 -> RGBA8 color conversion for CPU fallback & testing,
//! plus a smooth animated NV12 test-stream generator for zero-asset verification.

use iney_render::YcbcrMatrix;

/// Converts a semi-planar 8-bit NV12 frame (`Y` plane + interleaved `UV` 4:2:0 plane)
/// into tight RGBA8 pixels using BT.709 or BT.2020 studio-range coefficients.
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

    // Studio-range Y [16..235], Cb/Cr [16..240] -> sRGB [0..255].
    let (r_from_v, g_from_u, g_from_v, b_from_u) = match matrix {
        YcbcrMatrix::Bt709 => (1.7927_f32, -0.2132_f32, -0.5329_f32, 2.1124_f32),
        YcbcrMatrix::Bt2020 => (1.6787_f32, -0.1873_f32, -0.6504_f32, 2.1418_f32),
        YcbcrMatrix::Bt601 => (1.5960_f32, -0.3918_f32, -0.8130_f32, 2.0172_f32),
    };

    let uv_stride = width_px.div_ceil(2) * 2;
    for row in 0..height_px {
        let luma_row = row * width_px;
        let chroma_row = (row / 2) * uv_stride;
        for col in 0..width_px {
            let luma_byte = f32::from(*y_plane.get(luma_row + col).unwrap_or(&16));
            let chroma_idx = chroma_row + (col & !1);
            let u_val = f32::from(*uv_plane.get(chroma_idx).unwrap_or(&128));
            let v_val = f32::from(*uv_plane.get(chroma_idx + 1).unwrap_or(&128));

            let luma = (luma_byte - 16.0).max(0.0) * (255.0 / 219.0);
            let chroma_u = (u_val - 128.0) * (255.0 / 224.0);
            let chroma_v = (v_val - 128.0) * (255.0 / 224.0);

            let red = (luma + r_from_v * chroma_v).clamp(0.0, 255.0) as u8;
            let green = (luma + g_from_u * chroma_u + g_from_v * chroma_v).clamp(0.0, 255.0) as u8;
            let blue = (luma + b_from_u * chroma_u).clamp(0.0, 255.0) as u8;

            let dst = (luma_row + col) * 4;
            out_rgba[dst] = red;
            out_rgba[dst + 1] = green;
            out_rgba[dst + 2] = blue;
            out_rgba[dst + 3] = 255;
        }
    }
}

/// Generates a smooth, color-calibrated animated NV12 (BT.709) video frame at timestamp `time_sec`
/// (moving plasma waves + frame scan bar) — zero external video files required.
pub fn generate_animated_nv12_frame(width: u32, height: u32, time_sec: f32) -> (Vec<u8>, Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    let uv_w = w.div_ceil(2);
    let uv_h = h.div_ceil(2);
    let mut y_plane = vec![16_u8; w * h];
    let mut uv_plane = vec![128_u8; uv_w * 2 * uv_h];

    let bar_x = ((time_sec * 160.0) as usize) % w.max(1);
    let phase = time_sec * 2.2;

    for y in 0..h {
        let ny = (y as f32) / (h.max(1) as f32);
        let row_off = y * w;
        for x in 0..w {
            let nx = (x as f32) / (w.max(1) as f32);
            let wave =
                f32::midpoint((nx * 6.0 + phase).sin(), (ny * 4.5 - phase * 0.7).cos()) * 0.5 + 0.5;
            let mut luma = 36.0 + wave * 155.0;
            // Crisp moving sync bar across frame so 60fps smoothness is immediately visible.
            let dist = x.abs_diff(bar_x);
            if dist < 4 {
                luma = 228.0;
            }
            y_plane[row_off + x] = luma.clamp(16.0, 235.0) as u8;
        }
    }

    for cy in 0..uv_h {
        let ny = (cy as f32) / (uv_h.max(1) as f32);
        let row_off = cy * uv_w * 2;
        for cx in 0..uv_w {
            let nx = (cx as f32) / (uv_w.max(1) as f32);
            let u = 128.0 + ((nx * 4.0 + phase * 0.6).cos() * 58.0);
            let v = 128.0 + ((ny * 4.0 - phase * 0.8).sin() * 58.0);
            uv_plane[row_off + cx * 2] = u.clamp(16.0, 240.0) as u8;
            uv_plane[row_off + cx * 2 + 1] = v.clamp(16.0, 240.0) as u8;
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
