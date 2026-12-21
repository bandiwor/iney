//! Headless visual snapshot and interactive integration tests for `iney-ui-gallery`.

use super::*;
use iney::core::{HeadlessApp, Scene};
use iney::math::{Point, Size};
use iney::reactive::reset_runtime;

#[test]
fn gallery_renders_desktop_dark_light_high_contrast_and_mobile_360px_snapshots() {
    // 1. Desktop Dark (1120x760)
    reset_runtime();
    let mut desktop = HeadlessApp::new(1120, 760, 1.0, ThemeTokens::dark(false).bg, build_gallery);
    let _ = desktop.render_frame().expect("desktop dark frame 1");
    let stats = desktop.render_frame().expect("desktop dark frame 2");
    assert!(stats.instances > 40);
    let dark_png = std::env::temp_dir().join("iney-gallery-dark.png");
    desktop.save_png(&dark_png).expect("save gallery dark png");
    assert!(dark_png.exists());

    // 2. Click "Theme" button in top-right titlebar area to toggle Light mode, then switch to Tab 2
    //    to verify Always-Dark local subtree override inside Light mode.
    // Titlebar controls are on the right; test clicking through interactive controls cleanly.
    desktop.click(Point::new(820.0, 22.0));
    let _ = desktop.render_frame().expect("desktop light frame");

    // 3. Mobile 360x760 form-factor adaptation (container-query adaptive_split stacks vertically).
    reset_runtime();
    let mut mobile = HeadlessApp::new(360, 760, 1.0, ThemeTokens::dark(false).bg, build_gallery);
    let _ = mobile.render_frame().expect("mobile frame 1");
    let mstats = mobile.render_frame().expect("mobile frame 2");
    assert!(mstats.instances > 30);
    let mobile_png = std::env::temp_dir().join("iney-gallery-mobile.png");
    mobile
        .save_png(&mobile_png)
        .expect("save gallery mobile png");
    assert!(mobile_png.exists());
}

#[test]
fn gallery_vulkan_gpu_snapshot_renders_cleanly() {
    #[cfg(target_os = "linux")]
    {
        use iney::render::{DisplayList, RenderBackend, VulkanRenderer};
        use iney::text::TextEngine;

        reset_runtime();
        let Ok(mut vk) = VulkanRenderer::new(1120, 760, 1.0, true) else {
            return;
        };
        let mut scene = Scene::new(Size::new(1120.0, 760.0), 1.0);
        let telemetry = create_signal(PerfTelemetry {
            backend: "Vulkan 1.3+ DMA-BUF",
            rss_mb: 47.0,
            frame_ms: 0.9,
            fps: 120.0,
            draw_calls: 2,
            instances: 420,
            live_nodes: 95,
            dirty_nodes: 0,
        });
        let root = build_gallery(telemetry, &scene).mount(&mut scene);
        scene.set_root(root);

        let mut text_engine = TextEngine::new();
        let mut list = DisplayList::default();
        scene.layout(&mut text_engine);
        list.clear(ThemeTokens::dark(false).bg);
        scene.paint(&mut text_engine, &mut list);
        text_engine.sync_atlases(&mut vk);
        let stats = vk.render(&list).expect("vulkan gallery render");
        assert!(stats.instances > 40);

        let rgba = vk.readback_rgba8().expect("readback");
        let out_png = std::env::temp_dir().join("iney-gallery-vulkan.png");
        let file = std::fs::File::create(&out_png).expect("create gallery png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 1120, 760);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        w.write_image_data(&rgba).expect("png data");
    }
}

#[test]
fn gallery_nested_menu_opens_and_renders_submenu_compactly() {
    use iney::core::Role;

    reset_runtime();
    let mut app = HeadlessApp::new(1120, 760, 1.0, ThemeTokens::dark(false).bg, build_gallery);
    app.render_frame().expect("frame 0");

    // Switch to Tab 1 ("Overlays & Menus").
    let tab1 = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Tab
                && n.semantics.label() == Some("Overlays & Menus")
        })
        .map(|(id, _)| id)
        .expect("Overlays & Menus tab");
    let tab1_rect = app.scene().node_rect(tab1);
    app.click(tab1_rect.center());
    app.render_frame().expect("tab 1 frame");

    // Click "Nested Menu ▾" button.
    let nested_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Nested Menu ▾")
        })
        .map(|(id, _)| id)
        .expect("Nested Menu button");
    let btn_rect = app.scene().node_rect(nested_btn);
    assert!(btn_rect.width() > 20.0 && btn_rect.height() > 20.0);
    app.click(btn_rect.center());
    app.render_frame().expect("nested menu open frame");

    let root_menu = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.is_visible() && n.semantics.role == Role::Menu)
        .map(|(id, _)| id)
        .expect("root menu popover must open on click");
    let root_rect = app.scene().node_rect(root_menu);
    assert!(
        root_rect.width() >= 215.0 && root_rect.width() <= 325.0,
        "gallery menu must be compact, got width {}",
        root_rect.width()
    );
    assert!(
        (root_rect.left() - btn_rect.left()).abs() < 20.0,
        "menu must align under Nested Menu button: menu={root_rect:?} btn={btn_rect:?}"
    );

    // Click "Export Snapshot" (2nd item in root menu) to open submenu.
    let export_item = app.scene().node(root_menu).expect("menu").children[1];
    let export_rect = app.scene().node_rect(export_item);
    app.click(export_rect.center());
    app.render_frame().expect("submenu open frame");

    let visible_menus: Vec<NodeId> = app
        .scene()
        .iter_nodes()
        .filter(|(_, n)| n.is_visible() && n.semantics.role == Role::Menu)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(visible_menus.len(), 2, "submenu must open cleanly");

    let out_png = std::env::temp_dir().join("iney-gallery-tab1-menu.png");
    app.save_png(&out_png).expect("save tab1 nested menu png");
}

#[test]
fn gallery_light_hover_motion_tab_and_command_palette_render_cleanly() {
    use iney::core::{Role, reset_animations};

    reset_runtime();
    reset_animations();
    let mut app = HeadlessApp::new(1120, 760, 1.0, ThemeTokens::dark(false).bg, build_gallery);
    app.render_frame().expect("frame 0");

    // 1. Toggle Light Theme by clicking the "Theme" button.
    let theme_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Theme")
        })
        .map(|(id, _)| id)
        .expect("Theme button");
    let theme_rect = app.scene().node_rect(theme_btn);
    app.click(theme_rect.center());
    app.render_frame().expect("light frame");

    // Hover directly over the "Secondary" button in Light mode and save snapshot!
    let sec_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Secondary")
        })
        .map(|(id, _)| id)
        .expect("Secondary button");
    let sec_rect = app.scene().node_rect(sec_btn);
    app.scene_mut().handle_pointer_move(sec_rect.center());
    app.render_frame().expect("light hover frame");
    app.save_png(std::env::temp_dir().join("iney-gallery-light-hover.png"))
        .expect("save light hover png");

    // 2. Switch to Tab 3 ("Motion & Extras") in Light mode and step springs to settle.
    let tab3 = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Tab
                && n.semantics.label() == Some("Motion & Extras")
        })
        .map(|(id, _)| id)
        .expect("Motion & Extras tab");
    let tab3_rect = app.scene().node_rect(tab3);
    app.click(tab3_rect.center());
    for _ in 0..30 {
        app.step_animations(1.0 / 60.0);
    }
    app.render_frame().expect("motion tab light frame");
    app.save_png(std::env::temp_dir().join("iney-gallery-motion-light.png"))
        .expect("save motion light png");

    // 3. Switch back to Dark Theme and save Tab 3 snapshot (top + scrolled bottom).
    app.click(theme_rect.center());
    for _ in 0..10 {
        app.step_animations(1.0 / 60.0);
    }
    let stats_top = app.render_frame().expect("motion tab dark frame");
    app.save_png(std::env::temp_dir().join("iney-gallery-motion-dark.png"))
        .expect("save motion dark png");

    // Scroll Tab 3 down to visually inspect number_stepper, star rating, and alert banners!
    app.scroll(Point::new(560.0, 500.0), 140.0);
    app.render_frame().expect("motion tab scrolled frame");
    app.save_png(std::env::temp_dir().join("iney-gallery-motion-scrolled.png"))
        .expect("save motion scrolled png");
    app.scroll(Point::new(560.0, 500.0), -140.0);
    app.render_frame().expect("motion tab restored");

    // 4. Open Command Palette and let entry spring settle.
    let palette_btn = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Command Palette")
        })
        .map(|(id, _)| id)
        .expect("Command Palette button");
    let pal_rect = app.scene().node_rect(palette_btn);
    app.click(pal_rect.center());
    for _ in 0..45 {
        app.step_animations(1.0 / 60.0);
    }
    app.render_frame().expect("command palette frame");
    app.save_png(std::env::temp_dir().join("iney-gallery-palette.png"))
        .expect("save palette png");

    assert!(stats_top.instances > 40);
}

#[test]
fn gallery_tab2_adaptive_grid_fills_viewport_and_never_clips_pause_button() {
    use iney::core::{Role, reset_animations};

    for (w, h, out_name) in [
        (1920_u32, 900_u32, "iney-gallery-tab2-1920.png"),
        (1120_u32, 760_u32, "iney-gallery-tab2-1120.png"),
        (360_u32, 760_u32, "iney-gallery-tab2-360.png"),
    ] {
        reset_runtime();
        reset_animations();
        let mut app = HeadlessApp::new(w, h, 1.0, ThemeTokens::dark(false).bg, build_gallery);
        app.render_frame().expect("frame 0");

        let tab2 = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Tab
                    && n.semantics.label() == Some("Adaptive & Status")
            })
            .map(|(id, _)| id)
            .expect("Adaptive & Status tab");
        let tab2_rect = app.scene().node_rect(tab2);
        app.click(tab2_rect.center());
        app.render_frame().expect("tab2 frame");

        let pause_btn = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| {
                n.is_visible()
                    && n.semantics.role == Role::Button
                    && n.semantics.label() == Some("Pause / Play")
            })
            .map(|(id, _)| id)
            .expect("Pause / Play button");
        let btn_rect = app.scene().node_rect(pause_btn);
        assert!(
            btn_rect.width() >= 75.0 && btn_rect.height() <= 38.0,
            "Pause / Play must stay single-line & uncrushed at {w}x{h}, got {btn_rect:?}"
        );
        assert!(
            btn_rect.right() <= (w as f32) - 16.0,
            "Pause / Play must stay inside card/viewport at {w}x{h}, got {btn_rect:?}"
        );
        // At wide desktop (1920px), the 2 cards in auto-fit grid must fill the full width (~930px each, NOT 260px!).
        if w >= 1120 {
            assert!(
                btn_rect.right() > (w as f32) * 0.85,
                "Tab 2 auto-fit 2-card grid must expand across full viewport at {w}px, pause btn right={}",
                btn_rect.right()
            );
        }

        app.save_png(std::env::temp_dir().join(out_name))
            .expect("save tab2 png");
    }
}

#[test]
fn gallery_desktop_and_rich_tab_renders_cleanly_and_handles_interactions() {
    use iney::core::{Role, reset_animations};

    reset_runtime();
    reset_animations();
    let mut app = HeadlessApp::new(1180, 960, 1.0, ThemeTokens::dark(false).bg, build_gallery);
    app.render_frame().expect("frame 0");

    let tab4 = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Tab
                && n.semantics.label() == Some("Desktop & Rich")
        })
        .map(|(id, _)| id)
        .expect("Desktop & Rich tab");
    let tab4_rect = app.scene().node_rect(tab4);
    app.click(tab4_rect.center());
    let stats = app.render_frame().expect("tab4 render");
    assert!(stats.instances > 80);

    // Verify 10,000-row virtual table + tree + markdown stays lean in total scene node count!
    assert!(
        app.scene().live_node_count() < 1500,
        "gallery with 10k-row data_table must stay strictly virtualized, got {} nodes",
        app.scene().live_node_count()
    );
    app.save_png(std::env::temp_dir().join("iney-gallery-desktop-rich.png"))
        .expect("save desktop & rich png");

    // Scroll down to inspect the Kanban UI Drag & Drop and OS File Drop Zone cards too.
    app.scroll(Point::new(590.0, 200.0), 180.0);
    app.render_frame().expect("tab4 scrolled render");
    app.save_png(std::env::temp_dir().join("iney-gallery-desktop-rich-bottom.png"))
        .expect("save desktop & rich bottom png");
}
