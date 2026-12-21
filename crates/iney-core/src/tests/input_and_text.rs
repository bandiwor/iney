use std::cell::Cell;
use std::rc::Rc;

use iney_math::{Color, Point};
use iney_platform::{Key, Modifiers};
use iney_reactive::{create_signal, reset_runtime};

use crate::{FocusHandle, HeadlessApp, Role, col, rich_text, row, text, text_input};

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
                    .child(rich_text(iney_text::RichText::plain("fn main() {}")).non_selectable()),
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

    // 6. PointerLeft clears stuck hover state and invokes `on_hover(false)` (Report #09).
    let hovered = Rc::new(Cell::new(false));
    let hov_cb = Rc::clone(&hovered);
    let mut leave_app = HeadlessApp::new(240, 120, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(
            row()
                .w(120.0)
                .h(40.0)
                .cursor(iney_platform::CursorShape::Pointer)
                .on_hover(move |h| hov_cb.set(h)),
        )
    });
    leave_app.render_frame().expect("hover frame");
    leave_app
        .scene_mut()
        .handle_pointer_move(Point::new(40.0, 20.0));
    assert!(hovered.get());
    assert_eq!(
        leave_app.scene().cursor_shape(),
        iney_platform::CursorShape::Pointer
    );
    leave_app.scene_mut().handle_pointer_leave();
    assert!(!hovered.get());
    assert_eq!(
        leave_app.scene().cursor_shape(),
        iney_platform::CursorShape::Default
    );
}

#[test]
fn repeatable_zoom_keys_on_wheel_focus_hover_chaining_and_centered_anchors() {
    use crate::AnchorPlacement;
    use crate::app::runner::is_repeatable_key;
    use crate::popover;

    // 1. Holding Ctrl+= / Ctrl++ / Ctrl+- / Ctrl+_ is repeatable; Ctrl+S / Alt+= are not.
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let alt = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    assert!(is_repeatable_key(Key::Character('='), ctrl));
    assert!(is_repeatable_key(Key::Character('+'), ctrl));
    assert!(is_repeatable_key(Key::Character('-'), ctrl));
    assert!(is_repeatable_key(Key::Character('_'), ctrl));
    assert!(!is_repeatable_key(Key::Character('s'), ctrl));
    assert!(!is_repeatable_key(Key::Character('='), alt));

    // 2. `on_wheel`, `also_on_hover`, `on_focus`, and centered `AnchorPlacement::{Top, Right}`.
    reset_runtime();
    let wheel_sum = Rc::new(Cell::new(0.0_f32));
    let wheel_cb = Rc::clone(&wheel_sum);
    let hover_a = Rc::new(Cell::new(0_u32));
    let hover_b = Rc::new(Cell::new(0_u32));
    let ha = Rc::clone(&hover_a);
    let hb = Rc::clone(&hover_b);
    let kb_focused = Rc::new(Cell::new(false));
    let kf = Rc::clone(&kb_focused);
    let anchor_sig = create_signal(None);

    let mut app = HeadlessApp::new(480, 320, 1.0, Color::BLACK, move |_, _| {
        let btn = row()
            .capture_id(move |id| anchor_sig.set(Some(id)))
            .w(80.0)
            .h(32.0)
            .role(Role::Button)
            .focusable(true)
            .on_hover(move |h| {
                if h {
                    ha.set(ha.get() + 1);
                }
            })
            .also_on_hover(move |h| {
                if h {
                    hb.set(hb.get() + 1);
                }
            })
            .on_focus(move |vis| kf.set(vis))
            .on_wheel(move |_dx, dy| {
                wheel_cb.set(wheel_cb.get() + dy);
                true
            });
        col().w_full().h_full().p(80.0).child(btn).child(
            popover(None, AnchorPlacement::Top, 6.0, false)
                .bind_anchor_node(anchor_sig)
                .w(120.0)
                .h(28.0)
                .role(Role::Tooltip),
        )
    });
    app.render_frame().expect("anchor + wheel frame");

    // Centered `AnchorPlacement::Top` aligns horizontally with anchor center and sits above it.
    let btn_rect = app.scene().node_rect(anchor_sig.get().expect("anchor"));
    let tip_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| n.semantics.role == Role::Tooltip)
        .map(|(id, _)| id)
        .expect("tooltip popover");
    let tip_rect = app.scene().node_rect(tip_id);
    assert!(
        (tip_rect.center().x - btn_rect.center().x).abs() < 1.0,
        "AnchorPlacement::Top must center horizontally: tip={tip_rect:?}, anchor={btn_rect:?}"
    );
    assert!(
        tip_rect.bottom() <= btn_rect.top() - 5.0,
        "AnchorPlacement::Top must sit above anchor: tip={tip_rect:?}, anchor={btn_rect:?}"
    );

    // Chained `also_on_hover` fires BOTH handlers, and `on_wheel` receives deltas.
    app.scene_mut().handle_pointer_move(btn_rect.center());
    assert_eq!(hover_a.get(), 1);
    assert_eq!(hover_b.get(), 1);
    app.scene_mut().handle_scroll(0.0, 24.0);
    assert!((wheel_sum.get() - 24.0).abs() < 0.01);

    // Keyboard Tab triggers `on_focus(true)`.
    app.press_key(Key::Tab, Modifiers::default(), None);
    assert!(kb_focused.get());
}

#[test]
fn static_hover_skips_spurious_redraws_and_selective_virtual_refresh_rebuilds_only_dirty_slots() {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::virtual_list;

    reset_runtime();
    let dirty_indices = create_signal((0_u64, Vec::<usize>::new()));
    let scroll_to = create_signal(None::<usize>);
    let builds = Rc::new(Cell::new(0_usize));
    let builds_cb = Rc::clone(&builds);

    let mut app = HeadlessApp::new(320, 240, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(
                row()
                    .w_full()
                    .h(32.0)
                    .hover_bg(Color::from_srgb(0.2, 0.3, 0.4, 1.0))
                    .child(text("Hoverable")),
            )
            .child(
                virtual_list(50, 20.0, false, move |idx| {
                    builds_cb.set(builds_cb.get() + 1);
                    row().w_full().h(20.0).child(text(format!("row {idx}")))
                })
                .w_full()
                .flex_grow(1.0)
                .gap(0.0)
                .bind_virtual_refresh_indices(dirty_indices)
                .bind_virtual_scroll_to(scroll_to),
            )
    });
    app.render_frame().expect("initial frame");
    let _ = app.scene_mut().take_needs_redraw();

    // 1. Sweeping across static virtual rows (no `hover_bg`, no `on_hover`, no links)
    // must trigger ZERO spurious redraws!
    for i in 0..8 {
        app.scene_mut()
            .handle_pointer_move(Point::new(80.0, 42.0 + (i as f32) * 20.0));
        assert!(
            !app.scene_mut().take_needs_redraw(),
            "moving across static row {i} must not trigger a spurious GPU frame"
        );
    }
    app.scene_mut().handle_pointer_leave();
    assert!(
        !app.scene_mut().take_needs_redraw(),
        "leaving window from static nodes must not trigger a spurious GPU frame"
    );

    // 2. Entering and leaving a `hover_bg` node MUST trigger a redraw!
    app.scene_mut().handle_pointer_move(Point::new(40.0, 16.0));
    assert!(app.scene_mut().take_needs_redraw());
    app.scene_mut().handle_pointer_leave();
    assert!(app.scene_mut().take_needs_redraw());

    // 3. `bind_virtual_refresh_indices` rebuilds ONLY the dirty slot(s) and keeps all others mounted.
    let builds_before = builds.get();
    dirty_indices.set((1, vec![2]));
    app.render_frame().expect("after selective refresh");
    assert_eq!(
        builds.get() - builds_before,
        1,
        "selective virtual refresh for 1 index must build exactly 1 row"
    );

    // 4. `ScrollVirtualToIndex` for an already-visible index is a no-op (zero layout rebuilds).
    scroll_to.set(Some(2));
    app.scene_mut().apply_patches();
    let builds_after_noop_scroll = builds.get();
    app.render_frame().expect("after noop scroll");
    assert_eq!(builds.get(), builds_after_noop_scroll);
}

#[test]
fn wheel_event_delivers_modifiers_and_trimmed_single_line_input_centers_vertically() {
    use crate::scene::NodeContent;

    reset_runtime();
    crate::reset_animations();

    let last_wheel: Rc<Cell<Option<(f32, bool)>>> = Rc::new(Cell::new(None));
    let last_wheel_cb = Rc::clone(&last_wheel);
    let icon_id = create_signal(None);
    let input_id = create_signal(None);

    let mut app = HeadlessApp::new(360, 120, 1.0, Color::BLACK, move |_, _| {
        row()
            .w_full()
            .h(32.0)
            .px(10.0)
            .gap(8.0)
            .align_center()
            .on_wheel_event(move |ev| {
                last_wheel_cb.set(Some((ev.delta_y, ev.modifiers.ctrl)));
                true
            })
            .child(
                row()
                    .w(14.0)
                    .h(14.0)
                    .bg(Color::WHITE)
                    .capture_id(move |id| icon_id.set(Some(id))),
            )
            .child(
                text_input("Search across open buffers...")
                    .flex_grow(1.0)
                    .min_w(0.0)
                    .h_full()
                    .font_size(13.0)
                    .trim_text_box()
                    .clip()
                    .capture_id(move |id| input_id.set(Some(id))),
            )
    });
    app.render_frame().expect("frame");

    // 1. `on_wheel_event` receives exact `Modifiers` updated via `set_modifiers`.
    app.scene_mut().handle_pointer_move(Point::new(80.0, 16.0));
    app.scene_mut().set_modifiers(Modifiers {
        ctrl: true,
        ..Modifiers::default()
    });
    app.scene_mut().handle_scroll(0.0, -30.0);
    assert_eq!(last_wheel.get(), Some((-30.0, true)));

    // 2. Single-line `TextInput` with `trim_text_box()` fills the 32px row and aligns centers with the 14px icon.
    let ico_rect = app
        .scene()
        .node_rect(icon_id.get_untracked().expect("icon"));
    let inp_id = input_id.get_untracked().expect("input");
    let inp_rect = app.scene().node_rect(inp_id);
    assert!(
        (ico_rect.center().y - inp_rect.center().y).abs() < 0.5,
        "icon center ({}) and input center ({}) must align",
        ico_rect.center().y,
        inp_rect.center().y
    );
    let inp_node = app.scene().node(inp_id).expect("input node");
    let NodeContent::TextInput(data) = &inp_node.content else {
        panic!("expected TextInput");
    };
    assert!(data.style.trim_vertical_box);
    let shaped = data.cached.as_ref().expect("shaped placeholder");
    assert!(
        shaped.trim_top > 0.5 && shaped.logical_size.height < 13.0,
        "expected optically trimmed cap-height box, got trim_top={} h={}",
        shaped.trim_top,
        shaped.logical_size.height
    );
}

#[test]
fn rapid_font_zoom_atlas_growth_repaints_cleanly_without_blanking_earlier_text() {
    reset_runtime();
    crate::reset_animations();

    let zoom_size = create_signal(14.0_f32);
    let mut app = HeadlessApp::new(480, 260, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(8.0)
            .gap(8.0)
            // Static header text painted FIRST in the frame: if the R8 glyph atlas grows or clears
            // while painting the huge zoomed text below, `Scene::paint` MUST re-record the frame so
            // this header NEVER flickers blank!
            .child(
                text("HEADER TITLE ALWAYS VISIBLE 0123456789")
                    .font_size(14.0)
                    .text_color(Color::WHITE),
            )
            .child(
                col()
                    .w_full()
                    .flex_grow(1.0)
                    .clip()
                    .bind_children(
                        move || zoom_size.get().to_bits(),
                        move |bits| {
                            let sz = f32::from_bits(bits);
                            vec![
                                text(
                                    "ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789 !@#$%^&*()_+=-[]{};:'\",.<>?/\\|~`",
                                )
                                .font_size(sz)
                                .text_color(Color::WHITE),
                            ]
                        },
                    ),
            )
    });

    let count_header_lit_pixels = |pixels: &[u8]| -> usize {
        // Header occupies top ~30px rows of the 480px-wide RGBA8 buffer.
        pixels[..(480 * 30 * 4)]
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[0] > 40 || px[1] > 40 || px[2] > 40)
            .count()
    };

    app.render_frame().expect("baseline frame");
    let baseline_header = count_header_lit_pixels(app.renderer().pixels_rgba8());
    assert!(
        baseline_header > 150,
        "expected visible header glyphs, got {baseline_header}"
    );

    // Rapidly sweep font sizes up to 64px to force multiple R8 shelf-atlas growths!
    let mut grew = false;
    let initial_epoch = app.text_engine().atlas_epoch();
    for step in 0..36 {
        let next_sz = 14.0 + (step as f32) * 1.4;
        zoom_size.set(next_sz);
        app.render_frame().expect("zoom sweep frame");
        if app.text_engine().atlas_epoch() > initial_epoch {
            grew = true;
        }
        let header_lit = count_header_lit_pixels(app.renderer().pixels_rgba8());
        assert!(
            header_lit >= baseline_header / 2,
            "header text flickered/blanked during zoom to {next_sz}px! lit={header_lit} vs baseline={baseline_header}"
        );
    }
    assert!(
        grew,
        "expected rapid 14..64px full-ASCII sweep to grow the R8 glyph atlas at least once"
    );
}
