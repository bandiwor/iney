use std::io;

use iney_math::{Color, Corners, Point, Rect, Size};

use crate::{BackdropBlur, BoxShadow, Brush, DisplayList, PixelFormat, Quad, RenderBackend};

use super::VulkanRenderer;

fn require_vulkan_in_ci() -> bool {
    matches!(
        std::env::var("INEY_REQUIRE_VULKAN").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes")
    )
}

#[cfg(target_os = "linux")]
fn require_dmabuf_in_ci() -> bool {
    matches!(
        std::env::var("INEY_REQUIRE_DMABUF").as_deref(),
        Ok("1" | "true" | "TRUE" | "yes")
    )
}

fn init_vulkan_or_skip(test_name: &str, res: io::Result<VulkanRenderer>) -> Option<VulkanRenderer> {
    match res {
        Ok(vk) => Some(vk),
        Err(err) => {
            assert!(
                !require_vulkan_in_ci(),
                "{test_name}: INEY_REQUIRE_VULKAN is set, but Vulkan initialization failed: {err}"
            );
            eprintln!(
                "[iney-render] SKIP {test_name} (no Vulkan GPU; set INEY_REQUIRE_VULKAN=1 to require): {err}"
            );
            None
        }
    }
}

#[test]
fn live_vulkan_1_3_gpu_renders_sdf_gradient_shadow_and_blur() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_1_3_gpu_renders_sdf_gradient_shadow_and_blur",
        VulkanRenderer::new(160, 120, 1.0, false),
    ) else {
        return;
    };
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
        border_color: Color::WHITE.with_alpha(0.3),
        border_width: 0.0,
    });
    list.push_backdrop_blur(BackdropBlur {
        bounds: Rect::new(40.0, 40.0, 80.0, 40.0),
        corners: Corners::all(10.0),
        radius: 6.0,
        tint: Color::WHITE.with_alpha(0.15),
    });

    let stats = vk.render(&list).expect("vulkan render");
    assert!(stats.draw_calls >= 3, "expected SDF + Kawase blur passes");
    assert_eq!(stats.instances, 3);

    let rgba = vk.readback_rgba8().expect("gpu readback");
    let px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 160 + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    let bg = px(2, 2);
    let center = px(80, 60);
    assert_ne!(
        bg, center,
        "GPU frame must have distinct background vs card"
    );
    assert_eq!(center[3], 255);
}

#[cfg(target_os = "linux")]
#[test]
fn live_vulkan_dmabuf_export_produces_valid_fd_and_stride() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_dmabuf_export_produces_valid_fd_and_stride",
        VulkanRenderer::new(128, 128, 1.0, true),
    ) else {
        return;
    };
    if !vk.supports_dmabuf_export() {
        assert!(
            !require_dmabuf_in_ci(),
            "INEY_REQUIRE_DMABUF is set, but DMA-BUF export is unavailable on this GPU"
        );
        eprintln!(
            "[iney-render] SKIP live_vulkan_dmabuf_export_produces_valid_fd_and_stride (DMA-BUF unavailable; set INEY_REQUIRE_DMABUF=1 to require)"
        );
        return;
    }
    let info = vk.dmabuf_target(0).expect("exported dmabuf slot 0");
    assert!(info.fd >= 0);
    assert_eq!(info.width, 128);
    assert_eq!(info.height, 128);
    assert!(info.stride >= 128 * 4);

    let mut list = DisplayList::default();
    list.clear(Color::oklch(0.20, 0.02, 255.0));
    let stats = vk.render(&list).expect("dmabuf render");
    assert_eq!(stats.instances, 0);
}

#[test]
fn live_vulkan_grows_ssbo_past_initial_8192_instances() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_grows_ssbo_past_initial_8192_instances",
        VulkanRenderer::new(420, 380, 1.0, false),
    ) else {
        return;
    };
    let mut list = DisplayList::default();
    list.clear(Color::BLACK);
    for i in 0..9_000_usize {
        list.push_solid_quad(
            Rect::new((i % 100) as f32 * 4.0, (i / 100) as f32 * 4.0, 4.0, 4.0),
            Corners::ZERO,
            Color::WHITE,
            Color::TRANSPARENT,
            0.0,
        );
    }
    let stats = vk.render(&list).expect("render 9000 instances");
    assert_eq!(stats.instances, 9_000);
    let rgba = vk.readback_rgba8().expect("readback");
    let idx = (358 * 420 + 398) * 4;
    assert_eq!(&rgba[idx..idx + 4], &[255, 255, 255, 255]);
}

#[test]
fn live_vulkan_on_demand_grows_targets_ssbo_and_blur_lazily() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_on_demand_grows_targets_ssbo_and_blur_lazily",
        VulkanRenderer::new_for_window(160, 120, 1.0, true),
    ) else {
        return;
    };
    assert_eq!(vk.targets.len(), 1);
    assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (1, 1));
    #[cfg(target_os = "linux")]
    if vk.supports_dmabuf_export() {
        assert!(vk.dmabuf_target(0).is_some());
        assert!(vk.dmabuf_target(1).is_none());
    }

    // Grow swapchain ring on demand to slots 1 and 2.
    vk.prepare_target(1).expect("prepare slot 1");
    vk.prepare_target(2).expect("prepare slot 2");
    assert_eq!(vk.targets.len(), 3);
    #[cfg(target_os = "linux")]
    if vk.supports_dmabuf_export() {
        assert!(vk.dmabuf_target(2).is_some());
    }

    // First blur allocates half-resolution blur targets lazily and survives resize.
    let mut list = DisplayList::default();
    list.clear(Color::from_hex(0x0010_141E));
    for i in 0..70 {
        list.push_solid_quad(
            Rect::new((i % 10) as f32 * 10.0, (i / 10) as f32 * 10.0, 8.0, 8.0),
            Corners::ZERO,
            Color::WHITE,
            Color::TRANSPARENT,
            0.0,
        );
    }
    list.push_backdrop_blur(BackdropBlur {
        bounds: Rect::new(20.0, 20.0, 80.0, 40.0),
        corners: Corners::all(6.0),
        radius: 6.0,
        tint: Color::WHITE.with_alpha(0.15),
    });
    let stats = vk
        .render(&list)
        .expect("render with lazy SSBO growth + blur");
    assert_eq!(stats.instances, 71);
    assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (80, 60));

    // Resize collapses ring back to 1 target and recreates blur lazily on next blur render.
    vk.try_resize(Size::new(200.0, 140.0), 1.0)
        .expect("try_resize");
    assert_eq!(vk.targets.len(), 1);
    assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (80, 60));
    vk.render(&list).expect("render after resize");
    assert_eq!((vk.blur_ping.width, vk.blur_ping.height), (100, 70));
}

#[test]
fn live_vulkan_atlas_resize_failure_preserves_old_image_and_retries_cleanly() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_atlas_resize_failure_preserves_old_image_and_retries_cleanly",
        VulkanRenderer::new(128, 128, 1.0, false),
    ) else {
        return;
    };

    // 1. Upload initial 32x32 RGBA atlas.
    let small = vec![0xFF_u8; 32 * 32 * 4];
    let tid = vk
        .try_upload_texture(None, 32, 32, PixelFormat::Rgba8, &small)
        .expect("initial 32x32 atlas upload");
    let old_handle = vk.rgba_atlas_img.image;
    assert_eq!(
        (vk.rgba_atlas_img.width, vk.rgba_atlas_img.height),
        (32, 32)
    );

    // 2. Inject allocation failure when resizing to 64x64 -> must return Err and keep old handle intact.
    let big = vec![0x80_u8; 64 * 64 * 4];
    vk.fail_next_atlas_alloc = true;
    let err = vk
        .try_upload_texture(Some(tid), 64, 64, PixelFormat::Rgba8, &big)
        .expect_err("injected resize failure must propagate");
    assert_eq!(err.kind(), io::ErrorKind::OutOfMemory);
    assert_eq!(vk.rgba_atlas_img.image, old_handle);
    assert_eq!(
        (vk.rgba_atlas_img.width, vk.rgba_atlas_img.height),
        (32, 32)
    );

    // 3. Rendering with the preserved 32x32 atlas still works cleanly (no dangling handle).
    let mut list = DisplayList::default();
    list.clear(Color::BLACK);
    vk.render(&list).expect("render after failed atlas resize");

    // 4. Retry resize succeeds, replaces image cleanly, and Drop frees each handle once.
    vk.try_upload_texture(Some(tid), 64, 64, PixelFormat::Rgba8, &big)
        .expect("retry 64x64 atlas upload");
    assert_eq!(
        (vk.rgba_atlas_img.width, vk.rgba_atlas_img.height),
        (64, 64)
    );
    vk.render(&list).expect("render after successful retry");
}

#[test]
fn live_vulkan_timestamps_and_batched_atlas_upload_in_single_submit() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_timestamps_and_batched_atlas_upload_in_single_submit",
        VulkanRenderer::new(128, 128, 1.0, false),
    ) else {
        return;
    };

    // Upload RGBA atlas (full + subrect update) -> staged into pending_uploads without extra submit!
    let mut atlas = vec![0_u8; 32 * 32 * 4];
    let tid = vk
        .try_upload_texture(None, 32, 32, PixelFormat::Rgba8, &atlas)
        .expect("stage full RGBA atlas");
    // Paint solid bright green into subrect (0, 0, 16, 16).
    for y in 0..16 {
        for x in 0..16 {
            let off = (y * 32 + x) * 4;
            atlas[off..off + 4].copy_from_slice(&[0, 255, 0, 255]);
        }
    }
    vk.try_upload_texture_subrect(tid, 32, 32, 0, 0, 16, 16, PixelFormat::Rgba8, &atlas)
        .expect("stage RGBA subrect");
    assert_eq!(vk.pending_uploads.len(), 2);

    let mut list = DisplayList::default();
    list.clear(Color::BLACK);
    list.push_textured_quad(crate::TexturedQuad {
        bounds: Rect::new(16.0, 16.0, 96.0, 96.0),
        uv: Rect::new(0.0, 0.0, 0.5, 0.5),
        tint: Color::WHITE,
        texture: tid,
        corners: Corners::ZERO,
        is_alpha_mask: false,
    });

    let stats = vk.render(&list).expect("batched upload + render");
    assert!(vk.pending_uploads.is_empty());
    assert_eq!(stats.instances, 1);
    if vk.timestamp_pool.is_some() {
        assert!(
            stats.gpu_time_us > 0,
            "GPU timestamp query pool is active; expected real gpu_time_us > 0, got {stats:?}"
        );
    }

    // Verify the green subrect actually reached the GPU texture and rendered into the center!
    let rgba = vk.readback_rgba8().expect("readback");
    let center = (64 * 128 + 64) * 4;
    assert!(
        rgba[center + 1] > 200 && rgba[center] < 30 && rgba[center + 2] < 30,
        "expected batched green texture pixel at center, got {:?}",
        &rgba[center..center + 4]
    );
}

#[test]
fn live_vulkan_shared_device_multi_window_targets_switch_without_realloc() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_shared_device_multi_window_targets_switch_without_realloc",
        VulkanRenderer::new(160, 120, 1.0, false),
    ) else {
        return;
    };

    // Upload a shared RGBA texture on the single VkDevice / atlas.
    let green = [0_u8, 255, 0, 255].repeat(16 * 16);
    let tex = vk
        .try_upload_texture(None, 16, 16, PixelFormat::Rgba8, &green)
        .expect("upload shared atlas texture");

    // Window 1 (160x120): clear red + shared green quad.
    vk.select_window_surface(1, 160, 120, 1.0)
        .expect("select window 1");
    let mut list1 = DisplayList::default();
    list1.clear(Color::from_srgb(0.9, 0.1, 0.1, 1.0));
    list1.push_textured_quad(crate::TexturedQuad {
        bounds: Rect::new(40.0, 20.0, 80.0, 80.0),
        uv: Rect::new(0.0, 0.0, 1.0, 1.0),
        tint: Color::WHITE,
        texture: tex,
        corners: Corners::ZERO,
        is_alpha_mask: false,
    });
    vk.render(&list1).expect("render window 1");
    let win1_handle = vk.targets[0].image;

    // Window 2 (96x64): clear blue + same shared texture handle without re-uploading!
    vk.select_window_surface(2, 96, 64, 1.0)
        .expect("select window 2");
    let mut list2 = DisplayList::default();
    list2.clear(Color::from_srgb(0.1, 0.1, 0.9, 1.0));
    list2.push_textured_quad(crate::TexturedQuad {
        bounds: Rect::new(24.0, 16.0, 48.0, 32.0),
        uv: Rect::new(0.0, 0.0, 1.0, 1.0),
        tint: Color::WHITE,
        texture: tex,
        corners: Corners::ZERO,
        is_alpha_mask: false,
    });
    vk.render(&list2).expect("render window 2");
    let win2_rgba = vk.readback_rgba8().expect("readback window 2");
    let bg2 = &win2_rgba[0..4];
    let center2 = &win2_rgba[(32 * 96 + 48) * 4..(32 * 96 + 48) * 4 + 4];
    assert!(
        bg2[2] > 180 && bg2[0] < 60,
        "expected blue bg in win2, got {bg2:?}"
    );
    assert!(
        center2[1] > 200 && center2[2] < 40,
        "expected shared green texture in win2, got {center2:?}"
    );

    // Switch back to Window 1 -> must reuse its exact VkImage without reallocation!
    vk.select_window_surface(1, 160, 120, 1.0)
        .expect("switch back to window 1");
    assert_eq!(vk.targets[0].image, win1_handle);
    let win1_rgba = vk.readback_rgba8().expect("readback window 1");
    let bg1 = &win1_rgba[0..4];
    assert!(
        bg1[0] > 180 && bg1[2] < 60,
        "expected red bg in win1, got {bg1:?}"
    );

    // Release closed Window 2 cleanly while Window 1 keeps rendering.
    vk.release_window_surface(2);
    vk.render(&list1)
        .expect("render window 1 after closing win2");
}

#[test]
fn live_vulkan_backdrop_blur_as_first_command_blurs_clear_color() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_backdrop_blur_as_first_command_blurs_clear_color",
        VulkanRenderer::new(64, 64, 1.0, false),
    ) else {
        return;
    };

    // Frame 1: solid red so target contains bright red pixels.
    let mut red_list = DisplayList::default();
    red_list.clear(Color::from_srgb(1.0, 0.0, 0.0, 1.0));
    vk.render(&red_list).expect("render red frame");

    // Frame 2: clear to blue, with BackdropBlur as the very first command (zero preceding quads).
    let mut blur_list = DisplayList::default();
    blur_list.clear(Color::from_srgb(0.0, 0.0, 1.0, 1.0));
    blur_list.push_backdrop_blur(BackdropBlur {
        bounds: Rect::new(8.0, 8.0, 48.0, 48.0),
        corners: Corners::ZERO,
        radius: 6.0,
        tint: Color::TRANSPARENT,
    });
    vk.render(&blur_list)
        .expect("render first-command backdrop blur");

    let rgba = vk.readback_rgba8().expect("readback");
    let center = (32 * 64 + 32) * 4;
    assert!(
        rgba[center + 2] > 200 && rgba[center] < 30,
        "first-command backdrop blur must sample blue clear_color, not stale red frame: {:?}",
        &rgba[center..center + 4]
    );
}

#[test]
fn live_vulkan_culls_transparent_and_clipped_instances_and_caches_descriptors() {
    let Some(mut vk) = init_vulkan_or_skip(
        "live_vulkan_culls_transparent_and_clipped_instances_and_caches_descriptors",
        VulkanRenderer::new(128, 128, 1.0, false),
    ) else {
        return;
    };

    // Upload a tiny 8x8 opaque R8 glyph block into the R8 atlas to test kind==3 pad=0 + CPU gamma.
    let r8_pixels = vec![255_u8; 8 * 8];
    let r8_id = vk
        .try_upload_texture(None, 8, 8, PixelFormat::R8, &r8_pixels)
        .expect("upload r8 glyph");

    let mut list = DisplayList::default();
    list.clear(Color::from_srgb(0.05, 0.05, 0.08, 1.0));
    list.push_clip(Rect::new(0.0, 0.0, 64.0, 64.0), Corners::ZERO);
    // 1. Visible solid quad (kept).
    list.push_solid_quad(
        Rect::new(8.0, 8.0, 20.0, 20.0),
        Corners::ZERO,
        Color::from_srgb(0.9, 0.2, 0.2, 1.0),
        Color::TRANSPARENT,
        0.0,
    );
    // 2. Transparent quad with no border (culled).
    list.push_solid_quad(
        Rect::new(8.0, 8.0, 20.0, 20.0),
        Corners::ZERO,
        Color::TRANSPARENT,
        Color::TRANSPARENT,
        0.0,
    );
    // 3. Zero-opacity quad (culled).
    list.push_opacity(0.0);
    list.push_solid_quad(
        Rect::new(8.0, 8.0, 20.0, 20.0),
        Corners::ZERO,
        Color::WHITE,
        Color::TRANSPARENT,
        0.0,
    );
    list.pop_opacity();
    // 4. Quad strictly outside active clip rect (culled).
    list.push_solid_quad(
        Rect::new(90.0, 90.0, 20.0, 20.0),
        Corners::ZERO,
        Color::WHITE,
        Color::TRANSPARENT,
        0.0,
    );
    // 5. Offscreen R8 glyph strictly outside active clip rect (culled).
    list.push_textured_quad(crate::TexturedQuad {
        bounds: Rect::new(96.0, 96.0, 8.0, 8.0),
        uv: Rect::new(0.0, 0.0, 1.0, 1.0),
        texture: r8_id,
        tint: Color::WHITE,
        corners: Corners::ZERO,
        is_alpha_mask: true,
    });
    // 6. Visible R8 glyph inside clip rect (kept; verifies pad=0 + precomputed gamma).
    list.push_textured_quad(crate::TexturedQuad {
        bounds: Rect::new(40.0, 40.0, 8.0, 8.0),
        uv: Rect::new(0.0, 0.0, 1.0, 1.0),
        texture: r8_id,
        tint: Color::from_srgb(0.2, 0.9, 0.4, 1.0),
        corners: Corners::ZERO,
        is_alpha_mask: true,
    });
    list.pop_clip();

    let st1 = vk.render(&list).expect("render culled frame 1");
    assert_eq!(
        st1.instances, 2,
        "only the 1 visible quad + 1 visible glyph must reach GPU SSBO"
    );
    assert!(
        !vk.sdf_desc_dirty,
        "SDF descriptor set must stay clean after render"
    );

    let st2 = vk.render(&list).expect("render culled frame 2");
    assert_eq!(st2.instances, 2);
    assert!(!vk.sdf_desc_dirty);

    let rgba = vk.readback_rgba8().expect("readback");
    let glyph_px = (44 * 128 + 44) * 4;
    assert!(
        rgba[glyph_px + 1] > 180 && rgba[glyph_px] < 100,
        "visible R8 glyph with pad=0 and CPU gamma must render crisp green, got {:?}",
        &rgba[glyph_px..glyph_px + 4]
    );

    // Fused single-submit `render_and_readback_bgra8_into` must match `render` + `readback_bgra8_into`
    // pixel-for-pixel (including when an atlas upload is staged in the exact same command buffer).
    let mut ref_bgra = vec![0_u8; 128 * 128 * 4];
    vk.readback_bgra8_into(&mut ref_bgra)
        .expect("ref readback bgra8");
    let _ = vk
        .try_upload_texture(None, 8, 8, PixelFormat::R8, &r8_pixels)
        .expect("re-stage r8 glyph");
    let mut fused_bgra = vec![0_u8; 128 * 128 * 4];
    let st_fused = vk
        .render_and_readback_bgra8_into(&list, &mut fused_bgra)
        .expect("fused single-submit render+readback");
    assert_eq!(st_fused.instances, 2);
    assert_eq!(
        fused_bgra, ref_bgra,
        "fused single-submit render_and_readback_bgra8_into must produce identical BGRA8 pixels"
    );
}
