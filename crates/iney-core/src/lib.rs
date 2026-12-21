//! Core UI framework: flat arena scene graph, fluent builder API, layout engine,
//! top-layer + anchor positioning, `VirtualList`, focus/gestures, motion, and A11y semantics.

pub mod a11y;
pub mod app;
pub mod builder;
#[cfg(feature = "devtools")]
pub mod devtools;
pub mod dock;
pub mod headless;
pub mod motion;
pub mod scene;
pub mod style;
pub mod virtual_list;

use std::num::NonZeroU32;

use iney_math::Size;

pub use a11y::{
    A11yAction, A11yBridge, A11yDiff, A11yNode, A11yTree, AtSpiBridge, NsAccessibilityBridge,
    UiaBridge, atspi_state_bits, politeness_to_ns_priority, role_to_atspi,
    role_to_ns_accessibility, role_to_uia_control_type,
};
pub use app::{
    App, HeadlessApp, PerfTelemetry, WindowHandle, WindowManager, WindowOpenRequest, current_rss_mb,
};
pub use builder::{
    Component, FocusHandle, View, canvas, col, context_provider, dynamic_view, grid, image_canvas,
    modal_dialog, popover, render_component, rich_text, row, scoped_view, scroll_x, scroll_y,
    stack, text, text_input, text_reactive, virtual_list,
};
#[cfg(feature = "devtools")]
pub use devtools::{FrameTimingRing, InspectorNodeSummary, SceneInspection, devtools_overlay};
pub use dock::{DockNode, DockTab, DockTree, DropZone, PaneId, SplitAxis, SplitId};
pub use headless::{
    Disclosure, FieldValidation, NavOrientation, RovingAction, RovingNav, SelectionKind,
    SelectionState,
};
pub use iney_render::{Brush, LineCap, StrokeStyle, VectorPath};
pub use motion::{
    ReducedMotionBehavior, SpringConfig, SpringValue, has_active_animations, reset_animations,
    tick_animations, use_animation_loop, use_entry_spring, use_spring, use_spring_snappable,
    use_spring_with_reduced_motion,
};
pub use scene::{
    CanvasCallback, CanvasContext, DragPayload, ImageFrame, KeyContext, KeyEvent, LiveAnnouncement,
    NodePatch, PatchQueue, PointerDownEvent, Scene, WindowCommand, WindowCommandQueue,
};
pub use style::{
    Align, AnchorPlacement, BackdropBlurStyle, DisplayMode, GridTrack, Justify, Length, Overflow,
    OverlayKind, ScrollDirection, ShadowStyle, Style,
};
pub use virtual_list::VirtualListState;

/// Generational node handle inside the flat scene arena (`Option<NodeId>` is 8 bytes via niche).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId {
    pub index: u32,
    pub generation: NonZeroU32,
}

#[inline]
pub(crate) const fn next_generation(g: NonZeroU32) -> NonZeroU32 {
    match g.checked_add(1) {
        Some(next) => next,
        None => NonZeroU32::MIN,
    }
}

const _: () = {
    assert!(size_of::<NodeId>() == 8);
    assert!(size_of::<Option<NodeId>>() == 8);
};

/// Constraints passed top-down during single-pass layout (`Constraints -> Size`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxConstraints {
    pub min: Size,
    pub max: Size,
}

impl BoxConstraints {
    pub const UNBOUNDED: Self = Self {
        min: Size::ZERO,
        max: Size::INFINITY,
    };

    #[inline]
    pub const fn tight(size: Size) -> Self {
        Self {
            min: size,
            max: size,
        }
    }

    #[inline]
    pub const fn loose(max: Size) -> Self {
        Self {
            min: Size::ZERO,
            max,
        }
    }

    #[inline]
    pub fn constrain(self, size: Size) -> Size {
        size.clamp(self.min, self.max)
    }
}

/// Semantic accessibility role (bridges cleanly to AT-SPI / AccessKit / Android Accessibility).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Generic,
    Main,
    Navigation,
    Header,
    Footer,
    Heading(u8),
    Button,
    Link,
    TextInput,
    Checkbox,
    Switch,
    Slider,
    List,
    ListItem,
    Dialog,
    AlertDialog,
    Menu,
    MenuItem,
    TabList,
    Tab,
    TabPanel,
    Tooltip,
    ProgressBar,
    Image,
    Video,
    Separator,
    Table,
    Tree,
    TreeItem,
}

/// Live-region politeness for assistive technology announcements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LivePoliteness {
    #[default]
    Off,
    Polite,
    Assertive,
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn reactive_counter_modal_inert_and_100k_virtual_list_end_to_end() {
        reset_runtime();
        let count = create_signal(0_u32);
        let modal_open = create_signal(false);
        let submitted = Rc::new(std::cell::RefCell::new(String::new()));
        let submitted_ref = Rc::clone(&submitted);
        let btn_id = Rc::new(Cell::new(None));
        let btn_id_cap = Rc::clone(&btn_id);
        let input_id = Rc::new(Cell::new(None));
        let input_id_cap = Rc::clone(&input_id);

        let mut app = HeadlessApp::new(800, 600, 1.0, Color::from_hex(0x0010_141E), move |_, _| {
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(12.0)
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            col()
                                .capture_id(move |id| btn_id_cap.set(Some(id)))
                                .px(14.0)
                                .py(8.0)
                                .rounded(8.0)
                                .bg(Color::oklch(0.55, 0.18, 255.0))
                                .on_click(move || count.update(|c| *c += 1))
                                .child(text_reactive(move || format!("Clicks: {}", count.get()))),
                        )
                        .child(
                            text_input("Type message...")
                                .capture_id(move |id| input_id_cap.set(Some(id)))
                                .flex_grow(1.0)
                                .px(10.0)
                                .py(8.0)
                                .rounded(8.0)
                                .bg(Color::oklch(0.22, 0.01, 255.0))
                                .on_submit(move |val| {
                                    *submitted_ref.borrow_mut() = val.to_owned();
                                }),
                        ),
                )
                .child(
                    virtual_list(100_000, 48.0, true, |idx| {
                        row()
                            .p(8.0)
                            .rounded(8.0)
                            .bg(Color::oklch(0.20, 0.01, 255.0))
                            .child(text(format!("Message #{idx}")))
                    })
                    .flex_grow(1.0)
                    .w_full(),
                )
                .child(
                    modal_dialog(true, Color::BLACK.with_alpha(0.5))
                        .visible_when(move || modal_open.get())
                        .on_dismiss(move || modal_open.set(false))
                        .w(300.0)
                        .p(20.0)
                        .rounded(12.0)
                        .bg(Color::oklch(0.25, 0.02, 255.0))
                        .child(text("Modal Dialog")),
                )
        });

        let stats = app.render_frame().expect("first frame");
        assert!(stats.instances > 10);
        // 100,000 virtual items must materialize only O(visible) nodes!
        assert!(
            app.scene().live_node_count() < 120,
            "expected O(visible) nodes, got {}",
            app.scene().live_node_count()
        );

        // Click button -> signal increments.
        let btn_rect = app.scene().node_rect(btn_id.get().expect("btn"));
        app.click(btn_rect.center());
        assert_eq!(count.get(), 1);

        // Open modal -> clicking underlying button is blocked by `inert` & light-dismiss closes modal!
        modal_open.set(true);
        app.render_frame().expect("modal frame");
        assert!(app.scene().active_modal().is_some());
        app.click(btn_rect.center());
        assert_eq!(
            count.get(),
            1,
            "background button must be inert behind modal"
        );
        assert!(!modal_open.get(), "outside click must light-dismiss modal");

        // Focus text input, type Cyrillic + Latin, and press Enter.
        let inp_rect = app.scene().node_rect(input_id.get().expect("input"));
        app.render_frame().expect("post-modal frame");
        app.click(inp_rect.center());
        app.type_text("Привет iney");
        app.press_key(Key::Enter, Modifiers::default(), None);
        assert_eq!(submitted.borrow().as_str(), "Привет iney");
    }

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
    fn hover_cursor_inherits_pointer_over_button_text_and_click_beats_outer_drag() {
        reset_runtime();
        let dragged = create_signal(false);
        let closed = create_signal(false);
        let btn_id = Rc::new(Cell::new(None));
        let btn_cap = Rc::clone(&btn_id);
        let txt_id = Rc::new(Cell::new(None));
        let txt_cap = Rc::clone(&txt_id);

        let mut app = HeadlessApp::new(400, 120, 1.0, Color::BLACK, move |_, _| {
            row()
                .w_full()
                .h(44.0)
                .px(12.0)
                .justify_between()
                .align_center()
                .on_pointer_down(move |_, _| dragged.set(true))
                .child(text("Titlebar"))
                .child(
                    row()
                        .capture_id(move |id| btn_cap.set(Some(id)))
                        .w(32.0)
                        .h(32.0)
                        .align_center()
                        .justify_center()
                        .role(Role::Button)
                        .on_click(move || closed.set(true))
                        .child(text("×").capture_id(move |id| txt_cap.set(Some(id)))),
                )
        });
        app.render_frame().expect("render");

        let txt_rect = app.scene().node_rect(txt_id.get().expect("txt"));
        app.scene_mut().handle_pointer_move(txt_rect.center());
        assert_eq!(
            app.scene().cursor_shape(),
            iney_platform::CursorShape::Pointer,
            "hovering text inside a button must inherit Pointer cursor"
        );
        assert!(
            app.scene()
                .node(btn_id.get().expect("btn"))
                .expect("btn node")
                .interaction
                .hovered(),
            "parent button must stay hovered when pointer is over its text child"
        );

        app.click(txt_rect.center());
        assert!(closed.get(), "clicking button text must fire on_click");
        assert!(
            !dragged.get(),
            "outer header on_pointer_down must not hijack button press"
        );
    }

    #[test]
    fn slider_drag_capture_continues_outside_vertical_bounds() {
        reset_runtime();
        let val = create_signal(0.0_f32);
        let track_id = Rc::new(Cell::new(None));
        let track_cap = Rc::clone(&track_id);

        let mut app = HeadlessApp::new(400, 200, 1.0, Color::BLACK, move |_, _| {
            col().w_full().h_full().p(20.0).child(
                row()
                    .capture_id(move |id| track_cap.set(Some(id)))
                    .w(200.0)
                    .h(32.0)
                    .role(Role::Slider)
                    .on_pointer_down(move |pos, rect| {
                        let r = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                        val.set((r * 100.0).round());
                    })
                    .on_pointer_move(move |pos, rect| {
                        let r = ((pos.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
                        val.set((r * 100.0).round());
                    }),
            )
        });
        app.render_frame().expect("render");

        let rect = app.scene().node_rect(track_id.get().expect("track"));
        let start = Point::new(rect.left() + rect.width() * 0.2, rect.center().y);
        app.scene_mut().handle_pointer_move(start);
        app.scene_mut()
            .handle_pointer_button(iney_platform::MouseButton::Left, true, start);
        assert_eq!(val.get(), 20.0);

        // Drag far below the track horizontally to 80%.
        let dragged_pos = Point::new(rect.left() + rect.width() * 0.8, rect.bottom() + 90.0);
        app.scene_mut().handle_pointer_move(dragged_pos);
        assert_eq!(val.get(), 80.0);
        assert_eq!(
            app.scene().cursor_shape(),
            iney_platform::CursorShape::Grabbing
        );

        app.scene_mut()
            .handle_pointer_button(iney_platform::MouseButton::Left, false, dragged_pos);
        // Subsequent move after release must no longer scrub the slider.
        app.scene_mut()
            .handle_pointer_move(Point::new(rect.left() + 10.0, rect.bottom() + 90.0));
        assert_eq!(val.get(), 80.0);
    }

    #[test]
    fn text_input_shortcuts_clipboard_ime_guard_and_blur() {
        reset_runtime();
        let current = create_signal(String::new());
        let submits = create_signal(0_u32);
        let blurs = create_signal(0_u32);
        let inp_id = Rc::new(Cell::new(None));
        let inp_cap = Rc::clone(&inp_id);

        let mut app = HeadlessApp::new(500, 200, 1.0, Color::BLACK, move |_, _| {
            col().w_full().h_full().p(16.0).child(
                text_input("Type...")
                    .capture_id(move |id| inp_cap.set(Some(id)))
                    .w(300.0)
                    .h(36.0)
                    .px(10.0)
                    .py(8.0)
                    .on_text_change(move |s| current.set(s.to_owned()))
                    .on_submit(move |_| submits.update(|n| *n += 1))
                    .on_blur(move || blurs.update(|n| *n += 1)),
            )
        });
        app.render_frame().expect("render");
        let rect = app.scene().node_rect(inp_id.get().expect("inp"));
        app.click(rect.center());
        app.type_text("Hello world");
        assert_eq!(current.get(), "Hello world");

        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        // Ctrl+A then Ctrl+C
        app.press_key(Key::Character('a'), ctrl, None);
        app.press_key(Key::Character('c'), ctrl, None);
        assert_eq!(
            app.scene_mut().take_clipboard_write().as_deref(),
            Some("Hello world")
        );

        // Ctrl+X cuts entire selection
        app.press_key(Key::Character('x'), ctrl, None);
        assert_eq!(current.get(), "");
        assert_eq!(
            app.scene_mut().take_clipboard_write().as_deref(),
            Some("Hello world")
        );

        // Ctrl+V pastes back
        app.scene_mut().handle_key(
            Key::Character('v'),
            true,
            ctrl,
            None,
            Some(String::from("Pasted!")),
        );
        assert_eq!(current.get(), "Pasted!");

        // Ctrl+Z undo & Ctrl+Y redo
        app.press_key(Key::Character('z'), ctrl, None);
        assert_eq!(current.get(), "");
        app.press_key(Key::Character('y'), ctrl, None);
        assert_eq!(current.get(), "Pasted!");

        // IME composition blocks Enter-to-submit (MWG ime-safe-enter-submit).
        app.scene_mut()
            .handle_ime(iney_platform::ImeEvent::Preedit {
                text: String::from("nihon"),
                cursor: None,
            });
        app.press_key(Key::Enter, Modifiers::default(), None);
        assert_eq!(submits.get(), 0, "Enter must not submit during IME preedit");

        app.scene_mut()
            .handle_ime(iney_platform::ImeEvent::Commit(String::from("日本")));
        app.press_key(Key::Enter, Modifiers::default(), None);
        assert_eq!(submits.get(), 1);

        // Clicking outside triggers on_blur.
        app.click(Point::new(450.0, 180.0));
        assert_eq!(blurs.get(), 1);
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
    fn rich_text_selection_copy_links_spoilers_and_ui_and_os_drag_drop() {
        use iney_text::parse_inline_markdown;
        use std::path::PathBuf;

        reset_runtime();
        let clicked_url = create_signal(String::new());
        let dropped_card = create_signal(String::new());
        let card_clicks = create_signal(0_u32);
        let file_hover = create_signal(false);
        let dropped_files = create_signal(Vec::<PathBuf>::new());

        let rich_id = Rc::new(Cell::new(None));
        let card_id = Rc::new(Cell::new(None));
        let drop_id = Rc::new(Cell::new(None));
        let file_zone_id = Rc::new(Cell::new(None));
        let rich_cap = Rc::clone(&rich_id);
        let card_cap = Rc::clone(&card_id);
        let drop_cap = Rc::clone(&drop_id);
        let file_cap = Rc::clone(&file_zone_id);

        let mut app = HeadlessApp::new(720, 420, 1.0, Color::BLACK, move |_, _| {
            let parsed =
                parse_inline_markdown("Visit [iney](https://iney.dev) or reveal ||secret|| now");
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(16.0)
                .child(
                    rich_text(parsed)
                        .capture_id(move |id| rich_cap.set(Some(id)))
                        .w(500.0)
                        .on_link(move |url| clicked_url.set(url.to_owned())),
                )
                .child(
                    row()
                        .w_full()
                        .gap(16.0)
                        .child(
                            col()
                                .capture_id(move |id| card_cap.set(Some(id)))
                                .w(180.0)
                                .h(80.0)
                                .bg(Color::oklch(0.25, 0.02, 255.0))
                                .draggable("card", "task-42", "Task #42")
                                .on_click(move || card_clicks.update(|c| *c += 1))
                                .child(text("Task #42")),
                        )
                        .child(
                            col()
                                .capture_id(move |id| drop_cap.set(Some(id)))
                                .w(220.0)
                                .h(80.0)
                                .bg(Color::oklch(0.20, 0.02, 255.0))
                                .drop_target("card", move |payload, _, _| {
                                    dropped_card.set(payload.data.clone());
                                })
                                .child(text("Drop Column")),
                        ),
                )
                .child(
                    col()
                        .capture_id(move |id| file_cap.set(Some(id)))
                        .w(420.0)
                        .h(90.0)
                        .bg(Color::oklch(0.18, 0.02, 255.0))
                        .on_file_drag_over(move |over| file_hover.set(over))
                        .on_file_drop(move |paths, _| dropped_files.set(paths.to_vec()))
                        .child(text("OS File Drop Zone")),
                )
        });
        app.render_frame().expect("initial frame");

        // 1. RichText: select all via Ctrl+A + Ctrl+C masks unrevealed spoiler, then reveal & copy!
        let r_rect = app.scene().node_rect(rich_id.get().expect("rich"));
        app.click(Point::new(r_rect.left() + 4.0, r_rect.center().y));
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };
        app.press_key(Key::Character('a'), ctrl, None);
        app.press_key(Key::Character('c'), ctrl, None);
        let copied_masked = app.take_clipboard_write().expect("masked copy");
        assert!(copied_masked.contains("Visit iney"));
        assert!(copied_masked.contains("•••"));
        assert!(!copied_masked.contains("secret"));

        // Click directly on the link word ("iney") to verify link callback fires.
        let link_pt = Point::new(r_rect.left() + 52.0, r_rect.center().y);
        app.click(link_pt);
        assert_eq!(clicked_url.get(), "https://iney.dev");

        // 2. Internal UI Drag & Drop: click fires on_click, drag > 5px drops payload without click!
        let c_rect = app.scene().node_rect(card_id.get().expect("card"));
        let d_rect = app.scene().node_rect(drop_id.get().expect("drop"));
        app.click(c_rect.center());
        assert_eq!(card_clicks.get(), 1);
        app.drag(c_rect.center(), d_rect.center());
        assert_eq!(dropped_card.get(), "task-42");
        assert_eq!(card_clicks.get(), 1, "dragging must not trigger click");

        // 3. OS File Drop Zone: hover sets state, drop delivers paths and clears hover.
        let f_rect = app
            .scene()
            .node_rect(file_zone_id.get().expect("file zone"));
        app.file_drag_move(f_rect.center());
        assert!(file_hover.get());
        app.render_frame().expect("drop hover frame");
        app.drop_files(
            f_rect.center(),
            &[PathBuf::from("/tmp/hello.rs"), PathBuf::from("/tmp/doc.md")],
        );
        assert!(!file_hover.get());
        assert_eq!(dropped_files.get().len(), 2);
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
        let scene::NodeContent::VirtualList(vl) = &app6.scene().node(root6).expect("vl").content
        else {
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
    fn on_click_async_on_submit_async_and_unmount_cancellation() {
        use iney_runtime::{reset_local_executor, sleep};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        struct DropCounter(Arc<AtomicUsize>);
        impl Drop for DropCounter {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        reset_runtime();
        reset_local_executor();

        let click_result = create_signal(String::new());
        let submit_result = create_signal(String::new());
        let click_seq = Rc::new(Cell::new(0_u32));
        let click_seq_cap = Rc::clone(&click_seq);
        let dropped = Arc::new(AtomicUsize::new(0));
        let dropped_cap = Arc::clone(&dropped);

        let btn_id = Rc::new(Cell::new(None));
        let btn_cap = Rc::clone(&btn_id);
        let inp_id = Rc::new(Cell::new(None));
        let inp_cap = Rc::clone(&inp_id);
        let unmount_btn_id = Rc::new(Cell::new(None));
        let unmount_btn_cap = Rc::clone(&unmount_btn_id);

        let mut app = HeadlessApp::new(500, 300, 1.0, Color::BLACK, move |_, _| {
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(12.0)
                .child(
                    col()
                        .capture_id(move |id| btn_cap.set(Some(id)))
                        .w(160.0)
                        .h(36.0)
                        .bg(Color::WHITE)
                        .on_click_async(move || {
                            let id = click_seq_cap.get() + 1;
                            click_seq_cap.set(id);
                            async move {
                                // First click sleeps longer so second click cancels it!
                                let delay = if id == 1 { 40 } else { 5 };
                                sleep(Duration::from_millis(delay)).await;
                                click_result.set(format!("req-{id}"));
                            }
                        })
                        .child(text("Load")),
                )
                .child(
                    text_input("Message")
                        .capture_id(move |id| inp_cap.set(Some(id)))
                        .w(240.0)
                        .h(36.0)
                        .on_submit_async(move |val| async move {
                            sleep(Duration::from_millis(5)).await;
                            submit_result.set(format!("sent:{val}"));
                        }),
                )
                .child(
                    col()
                        .capture_id(move |id| unmount_btn_cap.set(Some(id)))
                        .w(160.0)
                        .h(36.0)
                        .bg(Color::WHITE)
                        .on_click_async(move || {
                            let guard = DropCounter(Arc::clone(&dropped_cap));
                            async move {
                                let _guard = guard;
                                sleep(Duration::from_secs(60)).await;
                            }
                        })
                        .child(text("Long Task")),
                )
        });
        app.render_frame().expect("frame 1");

        // Rapid double click: click #1 is cancelled by click #2; only req-2 commits.
        let btn_rect = app.scene().node_rect(btn_id.get().expect("btn"));
        app.click(btn_rect.center());
        app.tick_async();
        app.click(btn_rect.center());
        assert!(app.wait_until(Duration::from_millis(200), || click_result.get() == "req-2"));
        // Even after waiting past click #1's 40ms window, req-1 never overwrites req-2.
        app.wait_async(Duration::from_millis(60));
        assert_eq!(click_result.get(), "req-2");

        // Async text_input submit delivers owned String across await.
        let inp_rect = app.scene().node_rect(inp_id.get().expect("inp"));
        app.click(inp_rect.center());
        app.type_text("hello async");
        app.press_key(Key::Enter, Modifiers::default(), None);
        assert!(app.wait_until(Duration::from_millis(200), || {
            submit_result.get() == "sent:hello async"
        }));

        // Unmounting a node cancels its in-flight 60s async task immediately and drops its state.
        let unmount_id = unmount_btn_id.get().expect("unmount btn");
        let unmount_rect = app.scene().node_rect(unmount_id);
        app.click(unmount_rect.center());
        app.tick_async();
        assert_eq!(dropped.load(Ordering::SeqCst), 0);

        app.scene_mut().remove_subtree(unmount_id);
        app.tick_async();
        assert_eq!(
            dropped.load(Ordering::SeqCst),
            1,
            "unmounting node must immediately cancel and drop in-flight on_click_async task"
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
    fn headless_app_drop_disposes_app_scope_effects_animations_and_tasks() {
        use iney_reactive::{create_effect, spawn_local_scoped};
        use iney_runtime::{active_local_task_count, reset_local_executor};

        reset_runtime();
        reset_animations();
        reset_local_executor();

        // External signal created outside the app must stay alive and usable after app closes.
        let external = create_signal(0_i32);
        let observed = Rc::new(Cell::new(0_i32));
        let obs_clone = Rc::clone(&observed);

        let app = HeadlessApp::new(90, 60, 1.0, Color::WHITE, move |_, _| {
            create_effect(move || {
                obs_clone.set(external.get());
            });
            let _anim = use_animation_loop(1.0, || true, || false);
            let _task = spawn_local_scoped(std::future::pending::<()>());
            text("hi")
        });

        assert!(has_active_animations());
        assert_eq!(active_local_task_count(), 1);
        assert_eq!(observed.get(), 0);

        drop(app);
        external.set(42);

        assert!(!has_active_animations());
        assert_eq!(active_local_task_count(), 0);
        assert_eq!(
            observed.get(),
            0,
            "disposed app effect must not fire after app drop"
        );
        assert_eq!(external.get(), 42);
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
        if let scene::NodeContent::VirtualList(v) = &a_vl.scene().node(vl_root).expect("vl").content
        {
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
        if let scene::NodeContent::VirtualList(v) = &a_vl.scene().node(vl_root).expect("vl").content
        {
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
    fn component_protocol_and_scoped_context_provider_dispose_cleanly() {
        use iney_reactive::{provide_context, reset_runtime, use_context};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone)]
        struct BrandColor(Color, Arc<AtomicUsize>);
        impl Drop for BrandColor {
            fn drop(&mut self) {
                self.1.fetch_add(1, Ordering::SeqCst);
            }
        }

        struct BrandCard {
            title: String,
        }
        impl Component for BrandCard {
            fn render(self) -> View {
                let brand = use_context::<BrandColor>();
                col().w(100.0).h(40.0).bg(brand.0).child(text(self.title))
            }
        }

        reset_runtime();
        let outer_drops = Arc::new(AtomicUsize::new(0));
        let inner_drops = Arc::new(AtomicUsize::new(0));
        let outer_flag = Arc::clone(&outer_drops);
        let inner_flag = Arc::clone(&inner_drops);

        let red = Color::from_hex(0x00FF_0000);
        let blue = Color::from_hex(0x0000_00FF);

        let mut app = HeadlessApp::new(240, 120, 1.0, Color::BLACK, move |_, _| {
            provide_context(BrandColor(red, Arc::clone(&outer_flag)));
            col()
                .w_full()
                .h_full()
                .component(BrandCard {
                    title: String::from("Outer"),
                })
                .child(context_provider(
                    BrandColor(blue, Arc::clone(&inner_flag)),
                    || {
                        render_component(BrandCard {
                            title: String::from("Inner"),
                        })
                    },
                ))
        });
        app.render_frame().expect("frame 0");

        let root = app.scene().root().expect("root");
        let children = app.scene().node(root).expect("root").children.clone();
        assert_eq!(children.len(), 2);
        // Outer card saw red, inner context_provider card saw blue!
        assert_eq!(
            app.scene().node(children[0]).expect("outer").style.bg_color,
            red
        );
        assert_eq!(
            app.scene().node(children[1]).expect("inner").style.bg_color,
            blue
        );

        // Removing the inner subtree automatically disposes its context scope and drops BrandColor!
        let before = inner_drops.load(Ordering::SeqCst);
        app.scene_mut().remove_subtree(children[1]);
        assert_eq!(
            inner_drops.load(Ordering::SeqCst),
            before + 1,
            "removing context_provider subtree must dispose owned context scope"
        );
    }

    #[test]
    fn multi_window_shares_root_context_and_isolates_child_scene_and_scope() {
        use iney_platform::{WindowConfig, WindowKind};
        use iney_reactive::{Signal, on_cleanup, provide_context, use_context};
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        #[derive(Clone)]
        struct SharedCounter(Signal<u32>);

        reset_runtime();
        let primary_cleanups = Arc::new(AtomicUsize::new(0));
        let child_cleanups = Arc::new(AtomicUsize::new(0));
        let root_cleanups = Arc::new(AtomicUsize::new(0));
        let p_clean = Arc::clone(&primary_cleanups);
        let c_clean = Arc::clone(&child_cleanups);
        let r_clean = Arc::clone(&root_cleanups);
        let child_handle_slot: Rc<std::cell::RefCell<Option<WindowHandle>>> =
            Rc::new(std::cell::RefCell::new(None));
        let child_handle_cap = Rc::clone(&child_handle_slot);
        let open_btn_id = Rc::new(Cell::new(None));
        let open_btn_cap = Rc::clone(&open_btn_id);
        let child_btn_id = Rc::new(Cell::new(None));
        let child_btn_cap = Rc::clone(&child_btn_id);

        let mut app = HeadlessApp::new_with_setup(
            320,
            200,
            1.0,
            Color::BLACK,
            move |primary_id, _, _| {
                let shared = SharedCounter(create_signal(1_u32));
                provide_context(shared.clone());
                on_cleanup(move || {
                    r_clean.fetch_add(1, Ordering::SeqCst);
                });
                (primary_id, shared)
            },
            move |(primary_id, shared), _| {
                on_cleanup(move || {
                    p_clean.fetch_add(1, Ordering::SeqCst);
                });
                let wm = use_context::<WindowManager>();
                col().w_full().h_full().p(12.0).child(
                    col()
                        .capture_id(move |id| open_btn_cap.set(Some(id)))
                        .w(160.0)
                        .h(40.0)
                        .bg(Color::WHITE)
                        .on_click(move || {
                            let c_clean = Arc::clone(&c_clean);
                            let child_btn_cap = Rc::clone(&child_btn_cap);
                            let cfg = WindowConfig {
                                title: String::from("Inspector"),
                                size: Size::new(220.0, 140.0),
                                kind: WindowKind::Utility,
                                parent: Some(primary_id),
                                ..WindowConfig::default()
                            };
                            let handle = wm.open_window(cfg, Color::BLACK, move |_cid, _, _| {
                                // Child window inherits root context (`SharedCounter`)!
                                let inherited = use_context::<SharedCounter>();
                                on_cleanup(move || {
                                    c_clean.fetch_add(1, Ordering::SeqCst);
                                });
                                col().w_full().h_full().p(8.0).child(
                                    col()
                                        .capture_id(move |id| child_btn_cap.set(Some(id)))
                                        .w(120.0)
                                        .h(36.0)
                                        .bg(Color::WHITE)
                                        .on_click(move || inherited.0.update(|v| *v += 10))
                                        .child(text_reactive(move || {
                                            format!("Shared={}", inherited.0.get())
                                        })),
                                )
                            });
                            *child_handle_cap.borrow_mut() = Some(handle);
                        })
                        .child(text_reactive(move || format!("Primary={}", shared.0.get()))),
                )
            },
        );

        app.render_frame().expect("primary frame 1");
        assert_eq!(app.window_count(), 1);

        // Click button in primary window to open Utility child window via WindowManager.
        let open_rect = app.scene().node_rect(open_btn_id.get().expect("open btn"));
        app.click(open_rect.center());
        assert_eq!(app.window_count(), 2);

        let handle = child_handle_slot
            .borrow()
            .clone()
            .expect("child handle created");
        let child_id = handle.id().expect("child window id resolved");
        assert!(handle.is_open());
        assert_eq!(app.window_title(child_id), Some("Inspector"));
        assert_eq!(
            app.window_config(child_id).map(|c| (c.kind, c.parent)),
            Some((WindowKind::Utility, Some(app.primary_window_id())))
        );

        // Render both windows using the single shared TextEngine.
        let all_stats = app.render_all_windows().expect("render all windows");
        assert_eq!(all_stats.len(), 2);

        // Clicking inside child window mutates the shared root signal!
        let c_rect = app
            .window_scene(child_id)
            .expect("child scene")
            .node_rect(child_btn_id.get().expect("child btn"));
        app.click_in(child_id, c_rect.center());
        app.render_all_windows().expect("render after child click");

        // Retitling via WindowHandle updates the child window title.
        handle.set_title("Inspector (Updated)");
        app.process_window_commands();
        assert_eq!(app.window_title(child_id), Some("Inspector (Updated)"));

        // Closing ONLY the child window disposes ONLY the child's scope; primary & root stay live!
        handle.close();
        app.process_window_commands();
        assert_eq!(app.window_count(), 1);
        assert!(!handle.is_open());
        assert_eq!(child_cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(primary_cleanups.load(Ordering::SeqCst), 0);
        assert_eq!(root_cleanups.load(Ordering::SeqCst), 0);

        // Primary window continues rendering cleanly after child closes; dropping app cleans up primary + root.
        app.render_frame().expect("primary still healthy");
        drop(app);
        assert_eq!(primary_cleanups.load(Ordering::SeqCst), 1);
        assert_eq!(root_cleanups.load(Ordering::SeqCst), 1);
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
    fn dx_focus_handle_dynamic_children_rich_key_events_and_shortcuts() {
        use iney_platform::{ImeEvent, MouseButton};
        use iney_reactive::on_cleanup;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        reset_runtime();
        let editor_focus = FocusHandle::new();
        let search_focus = FocusHandle::new();
        let tabs = create_signal(vec![String::from("main.rs"), String::from("lib.rs")]);
        let cleanups = Arc::new(AtomicUsize::new(0));
        let cleanups_cb = Arc::clone(&cleanups);
        let editor_buf = Rc::new(std::cell::RefCell::new(String::new()));
        let buf_key = Rc::clone(&editor_buf);
        let buf_paste = Rc::clone(&editor_buf);
        let buf_ime = Rc::clone(&editor_buf);
        let shortcuts = Rc::new(Cell::new(0_u32));
        let sc_cb = Rc::clone(&shortcuts);
        let middle_clicks = Rc::new(Cell::new(0_u32));
        let mc_cb = Rc::clone(&middle_clicks);
        let alt_clicks = Rc::new(Cell::new(0_u32));
        let ac_cb = Rc::clone(&alt_clicks);
        let editor_id = Rc::new(Cell::new(None));
        let editor_id_cap = Rc::clone(&editor_id);
        let search_id = Rc::new(Cell::new(None));
        let search_id_cap = Rc::clone(&search_id);

        let mut app = HeadlessApp::new(600, 400, 1.0, Color::BLACK, move |_, _| {
            col()
                .w_full()
                .h_full()
                .on_shortcut(move |key, mods| {
                    if mods.ctrl && matches!(key, Key::Character('p' | 'P')) {
                        sc_cb.set(sc_cb.get() + 1);
                        true
                    } else {
                        false
                    }
                })
                .child(row().w_full().h(32.0).bind_children(
                    move || tabs.get(),
                    move |items| {
                        let cleanups_inner = Arc::clone(&cleanups_cb);
                        on_cleanup(move || {
                            cleanups_inner.fetch_add(1, Ordering::SeqCst);
                        });
                        items
                            .into_iter()
                            .map(|name| {
                                let mc = Rc::clone(&mc_cb);
                                row()
                                    .w(90.0)
                                    .h(28.0)
                                    .on_middle_click(move || mc.set(mc.get() + 1))
                                    .child(text(name))
                            })
                            .collect()
                    },
                ))
                .child(
                    text_input("Find...")
                        .capture_id(move |id| search_id_cap.set(Some(id)))
                        .focus_handle(search_focus)
                        .w(200.0)
                        .h(28.0),
                )
                .child(
                    col()
                        .capture_id(move |id| editor_id_cap.set(Some(id)))
                        .focus_handle(editor_focus)
                        .w_full()
                        .h(120.0)
                        .on_pointer_down_with_mods(move |_, _, mods| {
                            if mods.alt {
                                ac_cb.set(ac_cb.get() + 1);
                            }
                        })
                        .on_key_event(move |ev, kctx| match ev.key {
                            Key::Tab => {
                                buf_key.borrow_mut().push_str("    ");
                                true
                            }
                            Key::Character('c' | 'C') if ev.modifiers.ctrl => {
                                kctx.set_clipboard(buf_key.borrow().clone());
                                true
                            }
                            _ => {
                                if !ev.modifiers.ctrl
                                    && let Some(t) = ev.text
                                {
                                    buf_key.borrow_mut().push_str(t);
                                    true
                                } else {
                                    false
                                }
                            }
                        })
                        .on_paste(move |txt| {
                            buf_paste.borrow_mut().push_str(txt);
                            true
                        })
                        .on_ime(move |ev| {
                            if let ImeEvent::Commit(s) = ev {
                                buf_ime.borrow_mut().push_str(s);
                            }
                        })
                        .child(
                            rich_text(iney_text::RichText::plain("fn main() {}")).non_selectable(),
                        ),
                )
        });

        app.render_frame().expect("frame 1");

        // 1. Global Ctrl+P shortcut fires EVEN WHEN NOTHING IS FOCUSED!
        assert_eq!(app.scene().focused_node(), None);
        app.scene_mut().handle_key(
            Key::Character('p'),
            true,
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            None,
            None,
        );
        assert_eq!(shortcuts.get(), 1);

        // 2. FocusHandle focuses TextInput, and Ctrl+P STILL bubbles to on_shortcut!
        search_focus.focus();
        app.render_frame().expect("frame 2");
        assert_eq!(app.scene().focused_node(), search_id.get());
        app.scene_mut().handle_key(
            Key::Character('p'),
            true,
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            None,
            None,
        );
        assert_eq!(shortcuts.get(), 2);

        // 3. FocusHandle focuses custom editor; is_text_input_focused() is true (IME + Paste enabled!).
        editor_focus.focus();
        app.render_frame().expect("frame 3");
        assert_eq!(app.scene().focused_node(), editor_id.get());
        assert!(app.scene().is_text_input_focused());

        // Tab is consumed by custom editor (does NOT move focus away!), UTF-8 text, IME, Paste, Ctrl+C work!
        app.scene_mut()
            .handle_key(Key::Tab, true, Modifiers::default(), None, None);
        assert_eq!(app.scene().focused_node(), editor_id.get());
        app.scene_mut().handle_key(
            Key::Character('я'),
            true,
            Modifiers::default(),
            Some("я"),
            None,
        );
        assert!(app.scene_mut().handle_paste_text(editor_id.get(), "+clip"));
        app.scene_mut()
            .handle_ime(ImeEvent::Commit(String::from("+ime")));
        app.scene_mut().handle_key(
            Key::Character('c'),
            true,
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
            None,
            None,
        );
        assert_eq!(editor_buf.borrow().as_str(), "    я+clip+ime");
        assert_eq!(
            app.scene_mut().take_clipboard_write().as_deref(),
            Some("    я+clip+ime")
        );

        // 4. Alt+Click on non-selectable RichText inside editor focuses editor & fires on_pointer_down_with_mods!
        app.scene_mut().set_modifiers(Modifiers {
            alt: true,
            ..Modifiers::default()
        });
        let ed_rect = app.scene().node_rect(editor_id.get().unwrap());
        let click_pt = Point::new(ed_rect.left() + 12.0, ed_rect.top() + 8.0);
        app.scene_mut()
            .handle_pointer_button(MouseButton::Left, true, click_pt);
        app.scene_mut()
            .handle_pointer_button(MouseButton::Left, false, click_pt);
        assert_eq!(app.scene().focused_node(), editor_id.get());
        assert_eq!(alt_clicks.get(), 1);

        // 5. Middle-click on dynamically mounted tab works, and updating `tabs` disposes prior scope!
        app.scene_mut()
            .handle_pointer_button(MouseButton::Middle, true, Point::new(20.0, 12.0));
        assert_eq!(middle_clicks.get(), 1);
        assert_eq!(cleanups.load(Ordering::SeqCst), 0);
        tabs.set(vec![String::from("lib.rs")]);
        app.render_frame().expect("frame 4");
        assert_eq!(cleanups.load(Ordering::SeqCst), 1);
    }
}
