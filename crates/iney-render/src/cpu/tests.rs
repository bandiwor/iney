use iney_math::{Color, Corners, Point, Rect};

use crate::{
    BackdropBlur, BoxShadow, Brush, DisplayList, PixelFormat, Quad, RenderBackend, TextureId,
    TexturedQuad,
};

use super::CpuRenderer;

#[test]
fn cpu_renderer_draws_rounded_quad_shadow_blur_and_gradient() {
    let mut renderer = CpuRenderer::new(160, 120, 1.0);
    let mut list = DisplayList::default();
    list.clear(Color::from_hex(0x0010_141E));
    list.push_shadow(BoxShadow {
        bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
        corners: Corners::all(16.0),
        color: Color::BLACK.with_alpha(0.6),
        blur_radius: 12.0,
        spread: 0.0,
        offset: Point::new(0.0, 4.0),
    });
    list.push_quad(Quad {
        bounds: Rect::new(24.0, 24.0, 112.0, 72.0),
        corners: Corners::all(16.0),
        fill: Brush::linear_gradient(
            Point::new(24.0, 24.0),
            Point::new(136.0, 96.0),
            Color::oklch(0.65, 0.18, 250.0),
            Color::oklch(0.70, 0.17, 175.0),
        ),
        border_color: Color::WHITE.with_alpha(0.4),
        border_width: 0.0,
    });
    list.push_backdrop_blur(BackdropBlur {
        bounds: Rect::new(40.0, 40.0, 80.0, 40.0),
        corners: Corners::all(10.0),
        radius: 6.0,
        tint: Color::WHITE.with_alpha(0.15),
    });

    let stats = renderer.render(&list).expect("cpu render");
    assert_eq!(stats.instances, 3);

    let bg = renderer.pixel_at(2, 2);
    let card = renderer.pixel_at(80, 60);
    assert_ne!(bg, card);
    assert_eq!(card[3], 255);
}

#[test]
fn cpu_renderer_guards_texture_ids_undersized_buffers_and_subpixel_clear() {
    let mut renderer = CpuRenderer::new(32, 32, 1.0);

    // 1. Explicit TextureId upload followed by auto-allocated upload must not collide.
    let explicit = renderer.upload_texture(
        Some(TextureId::R8_DEFAULT),
        2,
        2,
        PixelFormat::R8,
        &[255, 255, 255, 255],
    );
    let auto_id = renderer.upload_texture(None, 1, 1, PixelFormat::Rgba8, &[0, 255, 0, 255]);
    assert_ne!(explicit, auto_id);

    // 2. Undersized texture buffer and negative/NaN bounds never panic.
    let bad_tex = renderer.upload_texture(None, 16, 16, PixelFormat::Rgba8, &[0; 4]);
    let mut list = DisplayList::default();
    list.clear(Color::from_srgb(1.0, 0.0, 0.0, 1.0));
    list.push_solid_quad(
        Rect::new(-40.0, -40.0, 10.0, 10.0),
        Corners::ZERO,
        Color::WHITE,
        Color::TRANSPARENT,
        0.0,
    );
    list.push_solid_quad(
        Rect::new(f32::NAN, 0.0, 10.0, 10.0),
        Corners::ZERO,
        Color::WHITE,
        Color::TRANSPARENT,
        0.0,
    );
    list.push_textured_quad(TexturedQuad {
        bounds: Rect::new(0.0, 0.0, 16.0, 16.0),
        uv: Rect::new(0.0, 0.0, 1.0, 1.0),
        texture: bad_tex,
        tint: Color::WHITE,
        corners: Corners::ZERO,
        is_alpha_mask: false,
    });
    renderer.render(&list).expect("safe render");
    assert_eq!(renderer.pixel_at(31, 16)[0], 255);

    // 3. A quad 0.4px narrower than the framebuffer must NOT skip clearing the rightmost pixel.
    let mut list2 = DisplayList::default();
    list2.clear(Color::from_srgb(0.0, 0.0, 1.0, 1.0));
    list2.push_solid_quad(
        Rect::new(0.0, 0.0, 31.6, 32.0),
        Corners::ZERO,
        Color::from_srgb(0.0, 1.0, 0.0, 1.0),
        Color::TRANSPARENT,
        0.0,
    );
    renderer.render(&list2).expect("subpixel right edge render");
    let right_px = renderer.pixel_at(31, 16);
    assert!(
        right_px[0] < 10 && right_px[2] > 50,
        "rightmost pixel must blend over blue clear_color, not stale red frame: {right_px:?}"
    );
}
