use std::cell::Cell;
use std::rc::Rc;

use iney_math::{Color, Point, Size};
use iney_platform::{Key, Modifiers};
use iney_reactive::{create_signal, reset_runtime};

use crate::{
    AnchorPlacement, DisplayMode, HeadlessApp, ImageFrame, Length, NodePatch, Scene, canvas, col,
    image_canvas, modal_dialog, popover, reset_animations, row, scene, scroll_y, text, text_input,
    text_reactive, tick_animations, use_animation_loop, virtual_list,
};

#[test]
fn anchor_popover_flips_inside_viewport() {
    reset_runtime();
    let pop_id = Rc::new(Cell::new(None));
    let pop_cap = Rc::clone(&pop_id);
    let pt = create_signal(Point::new(780.0, 580.0)); // near bottom-right corner!

    let mut app = HeadlessApp::new(800, 600, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(
            popover(None, AnchorPlacement::BottomStart, 4.0, true)
                .capture_id(move |id| pop_cap.set(Some(id)))
                .bind_anchor_point(pt)
                .w(180.0)
                .h(120.0)
                .bg(Color::WHITE),
        )
    });

    app.render_frame().expect("render");
    let rect = app.scene().node_rect(pop_id.get().expect("pop"));
    assert!(
        rect.right() <= 800.0,
        "popover overflowed right edge: {rect:?}"
    );
    assert!(
        rect.bottom() <= 600.0,
        "popover overflowed bottom edge: {rect:?}"
    );
    assert!(rect.left() >= 0.0 && rect.top() >= 0.0);
}

#[test]
fn modal_dialog_blocks_background_scroll() {
    reset_runtime();
    let scroll_id = Rc::new(Cell::new(None));
    let scroll_cap = Rc::clone(&scroll_id);

    let mut app = HeadlessApp::new(500, 300, 1.0, Color::BLACK, move |_, _| {
        let mut list = scroll_y()
            .capture_id(move |id| scroll_cap.set(Some(id)))
            .w_full()
            .h_full();
        for i in 0..30 {
            list = list.child(row().w_full().h(40.0).child(text(format!("Row {i}"))));
        }
        col().w_full().h_full().child(list).child(
            modal_dialog(true, Color::BLACK.with_alpha(0.5))
                .w(260.0)
                .h(140.0)
                .p(16.0)
                .bg(Color::WHITE)
                .child(text("Dialog")),
        )
    });
    app.render_frame().expect("render");
    // Scroll directly over the centered modal dialog.
    app.scroll(Point::new(250.0, 150.0), 40.0);
    let offset = app
        .scene()
        .node(scroll_id.get().expect("scroll"))
        .expect("scroll node")
        .scroll_offset();
    assert_eq!(
        offset.y, 0.0,
        "background scroll container must not scroll while modal is open"
    );
}

#[test]
fn core_regressions_u1_through_u6() {
    use iney_math::Transform2D;
    use iney_platform::ImeEvent;
    use iney_reactive::{create_scope, dispose_scope};

    reset_runtime();
    reset_animations();

    // U1: Removing subtrees disposes reactive effects so unmounted nodes emit 0 patches.
    let mut s = Scene::new(Size::new(320.0, 200.0), 1.0);
    let count = create_signal(0_i32);
    for _ in 0..100 {
        let id = text_reactive(move || count.get().to_string()).mount(&mut s);
        s.remove_subtree(id);
    }
    s.apply_patches();
    assert_eq!(s.live_node_count(), 0);
    count.set(1);
    assert_eq!(s.apply_patches(), 0);

    // U2: Disposing a scope unregisters its animations so tick_animations never panics.
    let (scope, _) = create_scope(|_| use_animation_loop(1.0, || true, || false));
    dispose_scope(scope);
    assert!(!tick_animations(1.0 / 60.0, false));

    // U3: Hiding a parent clears focus and stops keyboard + IME delivery.
    let mut s3 = Scene::new(Size::new(320.0, 200.0), 1.0);
    let show = create_signal(true);
    let val = create_signal(String::new());
    let r3 = col()
        .visible_when(move || show.get())
        .child(text_input("").on_text_change(move |t| val.set(t.to_owned())))
        .mount(&mut s3);
    s3.set_root(r3);
    s3.apply_patches();
    s3.handle_key(Key::Tab, true, Modifiers::default(), None, None);
    assert!(s3.focused_node().is_some());
    show.set(false);
    s3.apply_patches();
    s3.handle_key(
        Key::Character('a'),
        true,
        Modifiers::default(),
        Some("a"),
        None,
    );
    s3.handle_ime(ImeEvent::Commit(String::from("б")));
    assert_eq!(val.get(), "");

    // U4: Modal dialog with zero focusable controls still blocks background typing.
    let open = create_signal(false);
    let bg_typed = create_signal(false);
    let mut app4 = HeadlessApp::new(320, 200, 1.0, Color::BLACK, move |_, _| {
        col()
            .child(text_input("").on_text_change(move |_| bg_typed.set(true)))
            .child(
                modal_dialog(false, Color::BLACK)
                    .w(100.0)
                    .h(60.0)
                    .visible_when(move || open.get()),
            )
    });
    app4.render_frame().expect("u4 f1");
    app4.press_key(Key::Tab, Modifiers::default(), None);
    assert!(app4.scene().focused_node().is_some());
    open.set(true);
    app4.render_frame().expect("u4 f2");
    app4.type_text("a");
    assert!(!bg_typed.get());

    // U5: Translated button receives click at its visual center.
    let clicked = create_signal(false);
    let mut app5 = HeadlessApp::new(320, 200, 1.0, Color::BLACK, move |_, _| {
        col().child(
            col()
                .w(40.0)
                .h(40.0)
                .bg(Color::WHITE)
                .transform(Transform2D::translate(0.0, 100.0))
                .on_click(move || clicked.set(true)),
        )
    });
    app5.render_frame().expect("u5 f1");
    let root5 = app5.scene().root().expect("root5");
    let btn5 = app5.scene().node(root5).expect("n5").children[0];
    let c5 = app5.scene().node_rect(btn5).center();
    app5.click(Point::new(c5.x, c5.y + 100.0));
    assert!(clicked.get());

    // U6: VirtualList with short actual rows (12px) vs tall estimate (100px) fills viewport on frame 1.
    let mut app6 = HeadlessApp::new(320, 600, 1.0, Color::BLACK, |_, _| {
        virtual_list(1000, 100.0, false, |_| {
            col().h(12.0).w_full().bg(Color::WHITE)
        })
        .w_full()
        .h_full()
    });
    app6.render_frame().expect("u6 f1");
    let root6 = app6.scene().root().expect("root6");
    let scene::NodeContent::VirtualList(vl) = &app6.scene().node(root6).expect("vl").content else {
        panic!("expected virtual list");
    };
    let bottom = vl
        .visible_slots
        .values()
        .map(|&id| app6.scene().node_rect(id).bottom())
        .fold(0.0_f32, f32::max);
    assert!(
        bottom + vl.state.item_gap >= app6.scene().node_rect(root6).height(),
        "bottom={bottom}, mounted={}",
        vl.visible_slots.len()
    );
}

#[test]
fn empty_image_frame_clears_atlas_slot_and_stale_pixels() {
    reset_runtime();
    let black = ImageFrame {
        width: 4,
        height: 4,
        rgba: [0_u8, 0, 0, 255].repeat(16).into(),
    };
    let source = create_signal(black.clone());
    let mut app = HeadlessApp::new(40, 40, 1.0, Color::WHITE, move |_, _| {
        image_canvas(black).w_full().h_full().bind_image(source)
    });
    let center_px = |a: &HeadlessApp| -> [u8; 4] {
        let px = a.renderer().pixels_rgba8();
        let idx = (20 * 40 + 20) * 4;
        [px[idx], px[idx + 1], px[idx + 2], px[idx + 3]]
    };

    app.render_frame().expect("frame with black image");
    assert_eq!(center_px(&app), [0, 0, 0, 255]);

    // Transitioning to a 0x0 empty frame must clear the atlas slot and expose white background.
    source.set(ImageFrame {
        width: 0,
        height: 0,
        rgba: Vec::new().into(),
    });
    app.render_frame().expect("frame after clearing image");
    assert_eq!(center_px(&app), [255, 255, 255, 255]);

    // Subsequent non-empty frame uploads cleanly into a fresh slot.
    source.set(ImageFrame {
        width: 4,
        height: 4,
        rgba: [0_u8, 0, 0, 255].repeat(16).into(),
    });
    app.render_frame().expect("frame after restoring image");
    assert_eq!(center_px(&app), [0, 0, 0, 255]);
}

#[test]
fn programmable_canvas_caches_idle_frames_and_invalidates_reactively() {
    use iney_math::{Corners, Rect};
    use iney_render::{Brush, CustomShaderPass, SPIRV_MAGIC, StrokeStyle, VectorPath};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    reset_runtime();
    let draw_calls = Arc::new(AtomicUsize::new(0));
    let draw_calls_cb = Arc::clone(&draw_calls);
    let accent = create_signal(Color::from_srgb(0.95, 0.1, 0.1, 1.0));

    let mut app = HeadlessApp::new(160, 120, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(
            canvas(move |ctx| {
                draw_calls_cb.fetch_add(1, Ordering::SeqCst);
                let col_now = accent.get_untracked();
                // 1. GPU-native SDF quad in top-left quadrant.
                ctx.fill_rect(
                    Rect::new(8.0, 8.0, 48.0, 48.0),
                    Corners::all(6.0),
                    Brush::Solid(col_now),
                );
                // 2. Anti-aliased 2D vector circle + stroke in bottom-right quadrant.
                let mut path = VectorPath::new();
                path.add_circle(110.0, 72.0, 24.0);
                ctx.fill_path(&path, Color::from_srgb(0.1, 0.9, 0.2, 1.0));
                ctx.stroke_path(&path, Color::WHITE, StrokeStyle::new(2.0));
                // 3. Validated custom SPIR-V shader pass header.
                let spirv: Arc<[u32]> = Arc::from([SPIRV_MAGIC, 0x0001_0300, 0, 16, 0]);
                let pass = CustomShaderPass::new(
                    Rect::new(0.0, 0.0, 16.0, 16.0),
                    spirv,
                    "main",
                    &[1, 2, 3, 4],
                )
                .expect("valid SPIR-V header");
                ctx.custom_shader(pass).expect("push custom shader");
            })
            .w(160.0)
            .h(120.0)
            .invalidate_canvas_when(move || {
                let _ = accent.get();
            }),
        )
    });

    // Frame 1 invokes draw callback once and renders both SDF quad and vector circle!
    app.render_frame().expect("frame 1");
    assert_eq!(draw_calls.load(Ordering::SeqCst), 1);
    let px = app.renderer().pixels_rgba8();
    let quad_px = &px[(24 * 160 + 24) * 4..(24 * 160 + 24) * 4 + 4];
    let vec_px = &px[(72 * 160 + 110) * 4..(72 * 160 + 110) * 4 + 4];
    assert!(
        quad_px[0] > 200 && quad_px[2] < 50,
        "expected red quad: {quad_px:?}"
    );
    assert!(
        vec_px[1] > 200 && vec_px[0] < 50,
        "expected green circle: {vec_px:?}"
    );

    // Idle frames 2 & 3 must NOT re-invoke the user's canvas callback (0.0% idle work!).
    app.render_frame().expect("frame 2");
    app.render_frame().expect("frame 3");
    assert_eq!(draw_calls.load(Ordering::SeqCst), 1);

    // Mutating tracked signal invalidates the canvas and redraws with new blue color!
    accent.set(Color::from_srgb(0.1, 0.2, 0.95, 1.0));
    app.render_frame().expect("frame 4");
    assert_eq!(draw_calls.load(Ordering::SeqCst), 2);
    let px2 = app.renderer().pixels_rgba8();
    let quad_px2 = &px2[(24 * 160 + 24) * 4..(24 * 160 + 24) * 4 + 4];
    assert!(
        quad_px2[2] > 200 && quad_px2[0] < 50,
        "expected blue quad: {quad_px2:?}"
    );
}

#[test]
fn phase2_core_visibility_scroll_focus_ime_virtual_transform_and_touch_regressions() {
    use iney_math::Transform2D;
    use iney_platform::{ImeEvent, TouchPhase};

    let center_px = |a: &HeadlessApp, w: usize, h: usize| -> [u8; 4] {
        let px = a.renderer().pixels_rgba8();
        let idx = ((h / 2) * w + (w / 2)) * 4;
        [px[idx], px[idx + 1], px[idx + 2], px[idx + 3]]
    };

    // R2-4: DisplayMode::None hides painted block AND deactivates modal input blocking.
    reset_runtime();
    let hidden = create_signal(false);
    let bg_clicks = create_signal(0_u32);
    let mut a = HeadlessApp::new(100, 100, 1.0, Color::WHITE, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(
                col()
                    .w_full()
                    .h_full()
                    .bg(Color::WHITE)
                    .on_click(move || bg_clicks.update(|c| *c += 1)),
            )
            .child(
                modal_dialog(true, Color::BLACK)
                    .w(80.0)
                    .h(80.0)
                    .bg(Color::BLACK)
                    .bind_style_from(
                        move || hidden.get(),
                        |is_hidden, s| {
                            s.display = if is_hidden {
                                DisplayMode::None
                            } else {
                                DisplayMode::FlexColumn
                            };
                        },
                    ),
            )
    });
    a.render_frame().expect("modal visible");
    assert_eq!(center_px(&a, 100, 100), [0, 0, 0, 255]);
    assert!(a.scene().active_modal().is_some());
    hidden.set(true);
    a.render_frame().expect("modal display none");
    assert_eq!(center_px(&a, 100, 100), [255, 255, 255, 255]);
    assert!(a.scene().active_modal().is_none());
    a.click(Point::new(50.0, 50.0));
    assert_eq!(bg_clicks.get(), 1);

    // R2-5: Shrinking scrollable content clamps scroll_offset on both axes so view isn't blank.
    reset_runtime();
    let content_h = create_signal(400.0_f32);
    let mut a_scroll = HeadlessApp::new(100, 100, 1.0, Color::WHITE, move |_, _| {
        scroll_y().w_full().h_full().child(
            col()
                .w_full()
                .bind_height(move || Length::Px(content_h.get()))
                .bg(Color::BLACK),
        )
    });
    a_scroll.render_frame().expect("s0");
    a_scroll.scroll(Point::new(40.0, 40.0), 120.0);
    a_scroll.render_frame().expect("s1");
    let root_s = a_scroll.scene().root().expect("root");
    assert!(a_scroll.scene().node(root_s).expect("n").scroll_offset().y > 0.0);
    content_h.set(60.0);
    a_scroll.render_frame().expect("s2");
    assert_eq!(
        a_scroll.scene().node(root_s).expect("n").scroll_offset().y,
        0.0
    );
    assert_eq!(center_px(&a_scroll, 100, 100), [0, 0, 0, 255]);

    // R1-10 + R1-11: SetDisabled clears focus & fires on_blur once; remove_subtree detaches parent + redraws.
    reset_runtime();
    let mut s = Scene::new(Size::new(200.0, 80.0), 1.0);
    let blurs = create_signal(0_u32);
    let r = col().mount(&mut s);
    s.set_root(r);
    let inp = text_input("enter")
        .on_blur(move || blurs.update(|c| *c += 1))
        .mount(&mut s);
    s.add_child(r, inp);
    s.set_focus(Some(inp), true);
    s.patches().push(NodePatch::SetDisabled(inp, true));
    s.apply_patches();
    assert_eq!(s.focused_node(), None);
    assert!(!s.node(inp).expect("inp").interaction.focused());
    assert_eq!(blurs.get(), 1);
    s.take_needs_redraw();
    s.remove_subtree(inp);
    assert_eq!(s.node(r).expect("parent").children.len(), 0);
    assert!(s.take_needs_redraw());
    s.remove_subtree(r);
    assert_eq!(s.root(), None);

    // R1-13 + R1-14 + R2-9: VirtualList rebuild resets pin, accurate scroll offset, Tab visits visible slots.
    reset_runtime();
    let reported_y = create_signal(-1.0_f32);
    let mut a_vl = HeadlessApp::new(200, 100, 1.0, Color::WHITE, move |_, _| {
        virtual_list(100, 24.0, false, |i| {
            text(format!("item {i}")).h(24.0).on_click(|| {})
        })
        .w_full()
        .h_full()
        .on_scroll_state(move |_, y| reported_y.set(y))
    });
    a_vl.render_frame().expect("vl0");
    a_vl.press_key(Key::Tab, Modifiers::default(), None);
    assert!(
        a_vl.scene().focused_node().is_some(),
        "Tab must focus virtual list items"
    );
    a_vl.scroll(Point::new(50.0, 50.0), 10.0);
    a_vl.render_frame().expect("vl1");
    let vl_root = a_vl.scene().root().expect("vl root");
    if let scene::NodeContent::VirtualList(v) = &a_vl.scene().node(vl_root).expect("vl").content {
        assert_eq!(v.state.anchor_index, 1);
        assert!((reported_y.get() - (v.state.item_height(0) + v.state.item_gap)).abs() < 0.01);
    }
    a_vl.scene()
        .patches()
        .push(NodePatch::ScrollVirtualToBottom(vl_root));
    a_vl.render_frame().expect("vl bottom");
    a_vl.scene()
        .patches()
        .push(NodePatch::RebuildVirtualVisible(vl_root));
    a_vl.render_frame().expect("vl rebuild");
    if let scene::NodeContent::VirtualList(v) = &a_vl.scene().node(vl_root).expect("vl").content {
        assert_eq!(v.state.anchor_index, 0);
        assert!(!v.state.pinned_to_bottom);
    }

    // R2-6: Translated text selection matches untranslated selection.
    let select_at = |dx: f32| -> Option<String> {
        reset_runtime();
        let mut app = HeadlessApp::new(200, 80, 1.0, Color::WHITE, move |_, _| {
            col().w_full().h_full().child(
                text("abcdefghijkl")
                    .w(120.0)
                    .h(30.0)
                    .font_size(14.0)
                    .selectable()
                    .transform(Transform2D::translate(dx, 0.0)),
            )
        });
        app.render_frame().expect("sel");
        app.drag(Point::new(dx + 1.0, 10.0), Point::new(dx + 33.0, 10.0));
        app.press_key(
            Key::Character('c'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            None,
        );
        app.take_clipboard_write()
    };
    let baseline = select_at(0.0);
    assert!(baseline.is_some());
    assert_eq!(select_at(50.0), baseline);

    // R2-7 + R2-11 + R1-Risk-2: IME cleared on blur, no-op Backspace/Delete silent, paste focus guard.
    reset_runtime();
    let submitted = create_signal(false);
    let changes = create_signal(0_u32);
    let mut a_ime = HeadlessApp::new(200, 100, 1.0, Color::WHITE, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(
                text_input("a")
                    .h(40.0)
                    .on_text_change(move |_| changes.update(|c| *c += 1))
                    .on_submit(move |_| submitted.set(true)),
            )
            .child(text_input("b").h(40.0))
    });
    a_ime.render_frame().expect("ime0");
    a_ime.press_key(Key::Tab, Modifiers::default(), None);
    let first = a_ime.scene().focused_node().expect("first");
    a_ime.press_key(Key::Backspace, Modifiers::default(), None);
    a_ime.press_key(Key::Delete, Modifiers::default(), None);
    assert_eq!(
        changes.get(),
        0,
        "empty Backspace/Delete must not fire on_text_change"
    );
    a_ime.scene_mut().handle_ime(ImeEvent::Preedit {
        text: String::from("あ"),
        cursor: None,
    });
    a_ime.press_key(Key::Tab, Modifiers::default(), None);
    let second = a_ime.scene().focused_node().expect("second");
    assert_ne!(second, first);
    // Late async clipboard paste targeted at `first` must be ignored now that `second` has focus.
    assert!(!a_ime.scene_mut().handle_paste_text(Some(first), "late"));
    assert!(a_ime.scene_mut().handle_paste_text(Some(second), "ok"));
    a_ime.press_key(Key::Tab, Modifiers::default(), None);
    assert_eq!(a_ime.scene().focused_node(), Some(first));
    a_ime.press_key(Key::Enter, Modifiers::default(), None);
    assert!(
        submitted.get(),
        "IME preedit must be cleared on blur so Enter submits"
    );

    // R2-8: Unhandled keys on focused child bubble to ancestor container `on_key`.
    reset_runtime();
    let arrows = create_signal(0_u32);
    let mut a_key = HeadlessApp::new(160, 80, 1.0, Color::WHITE, move |_, _| {
        col()
            .w_full()
            .h_full()
            .on_key(move |k, _| {
                if k == Key::ArrowDown {
                    arrows.update(|c| *c += 1);
                    true
                } else {
                    false
                }
            })
            .child(col().w_full().h(32.0).focusable(true).on_click(|| {}))
    });
    a_key.render_frame().expect("key0");
    a_key.click(Point::new(20.0, 16.0));
    a_key.press_key(Key::ArrowDown, Modifiers::default(), None);
    assert_eq!(arrows.get(), 1);

    // R1-Risk-5: Touch tap activates button, touch drag scrolls container, cancel aborts tap.
    reset_runtime();
    let taps = create_signal(0_u32);
    let mut a_touch = HeadlessApp::new(120, 120, 1.0, Color::WHITE, move |_, _| {
        scroll_y().w_full().h_full().child(
            col()
                .w_full()
                .h(300.0)
                .on_click(move || taps.update(|c| *c += 1)),
        )
    });
    a_touch.render_frame().expect("t0");
    a_touch.touch(1, TouchPhase::Started, Point::new(40.0, 40.0));
    a_touch.touch(1, TouchPhase::Ended, Point::new(40.0, 40.0));
    assert_eq!(taps.get(), 1);
    a_touch.touch(2, TouchPhase::Started, Point::new(40.0, 80.0));
    a_touch.touch(2, TouchPhase::Moved, Point::new(40.0, 40.0));
    a_touch.touch(2, TouchPhase::Ended, Point::new(40.0, 40.0));
    assert_eq!(taps.get(), 1, "touch scroll must not trigger tap click");
    let troot = a_touch.scene().root().expect("troot");
    assert!(a_touch.scene().node(troot).expect("tn").scroll_offset().y > 0.0);
    a_touch.touch(3, TouchPhase::Started, Point::new(40.0, 40.0));
    a_touch.touch(3, TouchPhase::Cancelled, Point::new(40.0, 40.0));
    assert_eq!(taps.get(), 1, "cancelled touch must not fire click");
}

#[test]
fn style_extras_and_scroll_state_niches_preserve_equality_and_zero_index() {
    let a = crate::style::StyleExtras::default();
    let b = crate::style::StyleExtras::default();
    assert_eq!(a, b, "NONE == NONE must hold for NaN-niche style fields");

    let mut s = crate::Style::default();
    assert_eq!(s.shadow(), None);
    assert_eq!(s.backdrop_blur(), None);
    assert_eq!(s.bg_gradient(), None);
    assert_eq!(s.focus_ring_color(), None);
    s.set_shadow(Some(crate::ShadowStyle {
        color: Color::BLACK,
        blur_radius: 0.0,
        spread: 0.0,
        offset: Point::ZERO,
    }));
    assert!(s.shadow().is_some());
    s.set_shadow(None);
    assert_eq!(s.shadow(), None);

    let mut scroll = crate::scene::ScrollState::default();
    assert_eq!(scroll.pending_scroll_child(), None);
    scroll.set_pending_scroll_child(Some(0));
    assert_eq!(scroll.pending_scroll_child(), Some(0));
    assert_eq!(scroll.take_pending_scroll_child(), Some(0));
    assert_eq!(scroll.pending_scroll_child(), None);
}
