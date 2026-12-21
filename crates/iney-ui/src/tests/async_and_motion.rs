//! Spring animation settlement, extended interactive widget checks, and async button / dialog tests.

use crate::*;

#[test]
fn spring_animations_and_extended_widgets_work_and_settle_to_idle() {
    use iney_core::{HeadlessApp, Role, col, has_active_animations, reset_animations};
    use iney_reactive::{create_signal, reset_runtime};
    use std::rc::Rc;

    reset_runtime();
    reset_animations();
    let theme = Theme::new(ThemeTokens::dark(false));
    let sw = create_signal(false);
    let seg = create_signal(0_usize);
    let chip_sel = create_signal(false);
    let count = create_signal(5_i32);
    let page = create_signal(1_usize);
    let stars = create_signal(3_u8);
    let pal_open = create_signal(false);
    let cmd_ran = create_signal(false);

    let mut app = HeadlessApp::new(900, 720, 1.0, theme.get_untracked().bg, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(16.0)
            .gap(10.0)
            .child(switch(theme, "Spring Switch", sw))
            .child(segmented_control(theme, &["One", "Two", "Three"], seg))
            .child(chip(theme, "Vulkan", chip_sel, None))
            .child(number_stepper(theme, "Workers", count, 1, 10, 1))
            .child(pagination(theme, page, 4))
            .child(rating(theme, "Score", stars, 5))
            .child(command_palette(
                theme,
                pal_open,
                vec![CommandItem {
                    title: String::from("Run Quick Action"),
                    category: String::from("Actions"),
                    shortcut: Some(String::from("Ctrl+R")),
                    on_run: Rc::new(move || cmd_ran.set(true)),
                }],
            ))
    });
    app.render_frame().expect("frame 0");
    assert!(
        !has_active_animations(),
        "settled UI must start with zero active animations (0.0% idle CPU)"
    );

    // Toggle switch -> activates spring -> steps to settlement -> returns to idle.
    sw.set(true);
    assert!(
        has_active_animations(),
        "toggling switch must trigger spring"
    );
    let mut steps = 0;
    while app.step_animations(1.0 / 60.0) && steps < 240 {
        steps += 1;
    }
    assert!(steps > 3, "spring should animate over multiple frames");
    assert!(
        !has_active_animations(),
        "spring must settle cleanly back to zero idle CPU"
    );

    // Click Increase value on number_stepper, Page 3 on pagination, and 5 stars on rating.
    for (label, check_fn) in [
        (
            "Increase value",
            Box::new(move || count.get() == 6) as Box<dyn Fn() -> bool>,
        ),
        ("Page 3", Box::new(move || page.get() == 3)),
        ("5 of 5 stars", Box::new(move || stars.get() == 5)),
        ("Vulkan", Box::new(move || chip_sel.get())),
    ] {
        let id = app
            .scene()
            .iter_nodes()
            .find(|(_, n)| n.is_visible() && n.semantics.label() == Some(label))
            .map_or_else(|| panic!("missing widget labeled {label}"), |(id, _)| id);
        let r = app.scene().node_rect(id);
        app.click(r.center());
        app.render_frame().expect("click frame");
        assert!(check_fn(), "widget {label} did not update state on click");
    }

    // Open command palette and execute command.
    pal_open.set(true);
    for _ in 0..45 {
        app.step_animations(1.0 / 60.0);
    }
    app.render_frame().expect("palette frame");
    let cmd_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::MenuItem
                && n.semantics.label() == Some("Run Quick Action")
        })
        .map(|(id, _)| id)
        .expect("command palette item");
    let cmd_rect = app.scene().node_rect(cmd_id);
    app.click(cmd_rect.center());
    app.render_frame().expect("after palette click");
    assert!(cmd_ran.get(), "command item action must execute");
    assert!(
        !pal_open.get(),
        "command palette must auto-close on execute"
    );
}

#[test]
fn async_button_action_button_and_confirm_dialog_async_loading_states() {
    use iney_core::{HeadlessApp, Role, col};
    use iney_math::Color;
    use iney_reactive::{ActionState, create_async_action, create_signal, reset_runtime};
    use iney_runtime::{reset_local_executor, sleep};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct DialogDropFlag(Arc<AtomicUsize>);
    impl Drop for DialogDropFlag {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    reset_runtime();
    reset_local_executor();

    let theme = Theme::new(ThemeTokens::dark(false));
    let btn_runs = create_signal(0_u32);
    let dialog_open = create_signal(true);
    let attempt = create_signal(0_u32);

    let save_action = create_async_action(move |()| async move {
        sleep(Duration::from_millis(15)).await;
        Ok::<_, String>(String::from("saved"))
    });
    let save_action_check = save_action.clone();

    let mut app = HeadlessApp::new(720, 480, 1.0, Color::BLACK, move |_, _| {
        col()
            .w_full()
            .h_full()
            .p(16.0)
            .gap(12.0)
            .child(async_button(
                theme,
                "Load Data",
                Some(String::from("Loading…")),
                ButtonVariant::Primary,
                ButtonSize::Md,
                move || async move {
                    btn_runs.update(|n| *n += 1);
                    sleep(Duration::from_millis(20)).await;
                },
            ))
            .child(action_button(
                theme,
                "Save Action",
                Some(String::from("Saving…")),
                ButtonVariant::Secondary,
                ButtonSize::Md,
                save_action,
            ))
            .child(confirm_dialog_async(
                theme,
                dialog_open,
                "Delete Account",
                "This action cannot be undone.",
                "Delete",
                "Cancel",
                ButtonVariant::Danger,
                move || async move {
                    let n = attempt.get_untracked() + 1;
                    attempt.set(n);
                    sleep(Duration::from_millis(12)).await;
                    if n == 1 {
                        Err(String::from("Network timeout, retry"))
                    } else {
                        Ok(())
                    }
                },
            ))
    });

    app.render_frame().expect("frame 1");

    // 1. Confirm dialog first attempt fails -> stays open and renders error!
    let del_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Delete")
        })
        .map(|(id, _)| id)
        .expect("Delete confirm button");
    let del_rect = app.scene().node_rect(del_id);
    app.click(del_rect.center());
    app.render_frame().expect("pending frame");
    assert!(
        app.scene().node(del_id).expect("del").semantics.disabled(),
        "confirm button must be disabled while async handler runs"
    );
    // Second click during pending must be ignored.
    app.click(del_rect.center());
    app.wait_async(Duration::from_millis(200));
    app.render_frame().expect("after first attempt failed");
    assert!(
        !app.scene().node(del_id).expect("del").semantics.disabled(),
        "confirm button must re-enable after Err so user can retry"
    );
    assert!(dialog_open.get(), "dialog must stay open on Err");
    assert_eq!(
        attempt.get(),
        1,
        "double click during pending must be ignored"
    );

    // 2. Retry succeeds -> dialog closes automatically! (Re-fetch rect since error banner shifted footer down.)
    let del_rect_retry = app.scene().node_rect(del_id);
    app.click(del_rect_retry.center());
    assert!(app.wait_until(Duration::from_millis(200), || !dialog_open.get()));
    app.render_frame().expect("after dialog closed");

    // 3. Click async_button twice quickly -> disabled while loading, only 1 run executes!
    let load_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Load Data")
        })
        .map(|(id, _)| id)
        .expect("Load Data button");
    let load_rect = app.scene().node_rect(load_id);
    app.click(load_rect.center());
    app.render_frame().expect("async_button loading frame");
    assert!(
        app.scene()
            .node(load_id)
            .expect("load")
            .semantics
            .disabled()
    );
    app.click(load_rect.center());
    assert_eq!(
        btn_runs.get(),
        1,
        "double-click while loading must be ignored"
    );
    app.wait_async(Duration::from_millis(200));
    app.render_frame().expect("async_button settled");
    assert!(
        !app.scene()
            .node(load_id)
            .expect("load")
            .semantics
            .disabled()
    );

    // 4. action_button dispatches AsyncAction and settles to Success("saved").
    let save_id = app
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Save Action")
        })
        .map(|(id, _)| id)
        .expect("Save Action button");
    let save_rect = app.scene().node_rect(save_id);
    app.click(save_rect.center());
    app.render_frame().expect("action_button pending");
    assert!(save_action_check.is_pending());
    assert!(app.wait_until(Duration::from_millis(200), || {
        matches!(save_action_check.get(), ActionState::Success(ref s) if s == "saved")
    }));

    // 5. Unmounting an in-flight `confirm_dialog_async` mid-load must cancel cleanly without RefCell panic!
    let dlg_dropped = Arc::new(AtomicUsize::new(0));
    let dlg_dropped_cap = Arc::clone(&dlg_dropped);
    let dlg_open2 = create_signal(true);
    let mut app2 = HeadlessApp::new(640, 360, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(confirm_dialog_async(
            theme,
            dlg_open2,
            "Long Op",
            "Working...",
            "Confirm",
            "Cancel",
            ButtonVariant::Danger,
            move || {
                let guard = DialogDropFlag(Arc::clone(&dlg_dropped_cap));
                async move {
                    let _guard = guard;
                    sleep(Duration::from_secs(60)).await;
                    Ok(())
                }
            },
        ))
    });
    app2.render_frame().expect("dlg2 frame");
    let confirm_id = app2
        .scene()
        .iter_nodes()
        .find(|(_, n)| {
            n.is_visible()
                && n.semantics.role == Role::Button
                && n.semantics.label() == Some("Confirm")
        })
        .map(|(id, _)| id)
        .expect("Confirm button");
    app2.click(app2.scene().node_rect(confirm_id).center());
    app2.render_frame().expect("dlg2 pending");
    assert!(
        app2.scene()
            .node(confirm_id)
            .expect("confirm")
            .semantics
            .disabled()
    );
    let root2 = app2.scene().root().expect("root2");
    let dlg_node = app2.scene().node(root2).expect("r2").children[0];
    app2.scene_mut().remove_subtree(dlg_node);
    app2.tick_async();
    assert_eq!(
        dlg_dropped.load(Ordering::SeqCst),
        1,
        "unmounting pending confirm_dialog_async must cancel task without RefCell panic"
    );
}
