use std::cell::Cell;
use std::rc::Rc;

use iney_math::{Color, Size};
use iney_platform::{Key, Modifiers};
use iney_reactive::{create_signal, reset_runtime};

use crate::{
    Component, HeadlessApp, View, WindowHandle, WindowManager, col, context_provider,
    has_active_animations, modal_dialog, render_component, reset_animations, row, text, text_input,
    text_reactive, use_animation_loop, virtual_list,
};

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
fn headless_app_event_scope_drop_unregister_and_nested_context_provider() {
    use iney_reactive::{Signal, on_cleanup, use_context};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone)]
    struct OuterCtx(u32);
    #[derive(Clone)]
    struct InnerCtx(Signal<bool>, u32);

    reset_runtime();
    let outer_cleaned = Arc::new(AtomicUsize::new(0));
    let inner_cleaned = Arc::new(AtomicUsize::new(0));
    let oc = Arc::clone(&outer_cleaned);
    let ic = Arc::clone(&inner_cleaned);
    let clicked_pair = create_signal((0_u32, 0_u32));
    let wm_seen_in_click = create_signal(false);
    let show = create_signal(true);
    let nested_id = Rc::new(Cell::new(None));
    let nested_cap = Rc::clone(&nested_id);
    let plain_btn_id = Rc::new(Cell::new(None));
    let plain_cap = Rc::clone(&plain_btn_id);

    let mut app = HeadlessApp::new(300, 200, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .child(
                col()
                    .capture_id(move |id| plain_cap.set(Some(id)))
                    .w(100.0)
                    .h(40.0)
                    .bg(Color::WHITE)
                    .on_click(move || {
                        // Must resolve root WindowManager context in HeadlessApp::new!
                        let wm = use_context::<WindowManager>();
                        wm_seen_in_click.set(wm.open_count() == 1);
                    }),
            )
            .child(context_provider(OuterCtx(7), move || {
                on_cleanup(move || {
                    oc.fetch_add(1, Ordering::SeqCst);
                });
                context_provider(InnerCtx(show, 42), move || {
                    on_cleanup(move || {
                        ic.fetch_add(1, Ordering::SeqCst);
                    });
                    col()
                        .capture_id(move |id| nested_cap.set(Some(id)))
                        .w(100.0)
                        .h(40.0)
                        .bg(Color::WHITE)
                        .visible_when(|| use_context::<InnerCtx>().0.get())
                        .on_click(move || {
                            let o = use_context::<OuterCtx>().0;
                            let i = use_context::<InnerCtx>().1;
                            clicked_pair.set((o, i));
                        })
                        .child(text_reactive(|| {
                            let o = use_context::<OuterCtx>().0;
                            let i = use_context::<InnerCtx>().1;
                            format!("{o}:{i}")
                        }))
                })
            }))
    });
    app.render_frame().expect("frame 0");

    // 1. Plain button click inside HeadlessApp::new inherits root_scope (`WindowManager`).
    let plain_rect = app.scene().node_rect(plain_btn_id.get().expect("plain"));
    app.click(plain_rect.center());
    assert!(wm_seen_in_click.get());

    // 2. Nested context_provider preserves inner scope for visible_when, hooks, and on_click.
    let nid = nested_id.get().expect("nested");
    let nested_rect = app.scene().node_rect(nid);
    app.click(nested_rect.center());
    assert_eq!(clicked_pair.get(), (7, 42));

    // Removing the nested node disposes BOTH inner and outer scopes cleanly.
    app.scene_mut().remove_subtree(nid);
    assert_eq!(inner_cleaned.load(Ordering::SeqCst), 1);
    assert_eq!(outer_cleaned.load(Ordering::SeqCst), 1);

    // 3. Dropping HeadlessApp unregisters open windows from WindowManager.
    let wm = app.window_manager();
    let primary_id = app.primary_window_id();
    assert!(wm.is_open(primary_id));
    drop(app);
    assert!(!wm.is_open(primary_id));
    assert_eq!(wm.open_count(), 0);
}
