//! Tab 3 of `iney-ui-gallery`: Spring Motion Playground & Extended Rich UI Components.

use std::rc::Rc;

use iney_core::{Length, View, col, grid, row, text, text_reactive};
use iney_reactive::{Signal, create_effect, create_signal};
use iney_ui::{
    AvatarStatus, ButtonSize, ButtonVariant, Theme, ToastTone, adaptive_split, alert_banner,
    avatar, breadcrumb, button, card, chip, divider, kbd, number_stepper, pagination, progress,
    progress_ring, rating, search_input, segmented_control, skeleton_shimmer, spinner_animated,
    stat_card, switch,
};

pub type ToastFn = Rc<dyn Fn(&str, ToastTone)>;

pub fn build_motion_and_extras_tab(
    theme: Theme,
    active_tab: Signal<usize>,
    palette_open: Signal<bool>,
    push_toast: &ToastFn,
) -> View {
    let demo_progress_preset = create_signal(2_usize);
    let demo_progress_val = create_signal(0.75_f32);
    create_effect(move || {
        let target = match demo_progress_preset.get() {
            0 => 0.10,
            1 => 0.40,
            2 => 0.75,
            _ => 1.00,
        };
        demo_progress_val.set(target);
    });

    let spring_switch = create_signal(true);
    let animations_playing = create_signal(true);
    let loaders_active = create_signal(false);
    create_effect(move || {
        loaders_active.set(animations_playing.get() && active_tab.get() == 3);
    });

    let search_query = create_signal(String::new());
    let chip_vulkan = create_signal(true);
    let chip_wayland = create_signal(true);
    let chip_oklch = create_signal(false);
    let chip_dmabuf = create_signal(false);
    let chip_removable_visible = create_signal(true);
    let chip_removable_selected = create_signal(true);

    let worker_threads = create_signal(8_i32);
    let star_rating = create_signal(5_u8);
    let current_page = create_signal(2_usize);
    let info_alert_open = create_signal(true);
    let success_alert_open = create_signal(true);

    let stat_fps = create_signal(String::from("120 Hz"));
    let stat_ram = create_signal(String::from("48 MB"));
    let stat_widgets = create_signal(String::from("32+"));

    let toast_bc_home = Rc::clone(push_toast);
    let toast_bc_ws = Rc::clone(push_toast);

    // ---- KPI Stat Cards Row ----
    let stats_row = grid()
        .w_full()
        .grid_auto_fit(300.0)
        .gap(12.0)
        .child(stat_card(
            theme,
            "Compositor Motion",
            stat_fps,
            Some(String::from("0% idle")),
            true,
        ))
        .child(stat_card(
            theme,
            "Memory Footprint",
            stat_ram,
            Some(String::from("-38%")),
            true,
        ))
        .child(stat_card(
            theme,
            "Native UI Primitives",
            stat_widgets,
            Some(String::from("+13 new")),
            true,
        ));

    // ---- Motion Playground Card ----
    let motion_card = card(
        theme,
        Some("Spring Motion Playground (Zero Idle CPU & Reduced-Motion Aware)"),
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .flex_wrap()
                    .align_center()
                    .justify_between()
                    .child(segmented_control(
                        theme,
                        &["10%", "40%", "75%", "100%"],
                        demo_progress_preset,
                    ))
                    .child(
                        row()
                            .gap(8.0)
                            .align_center()
                            .child(button(
                                theme,
                                "Play / Pause Loaders",
                                ButtonVariant::Secondary,
                                ButtonSize::Sm,
                                move || animations_playing.update(|p| *p = !*p),
                            ))
                            .child(button(
                                theme,
                                "Command Palette",
                                ButtonVariant::Primary,
                                ButtonSize::Sm,
                                move || palette_open.set(true),
                            ))
                            .child(kbd(theme, "Ctrl+K")),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .align_center()
                    .child(
                        col()
                            .flex_grow(1.0)
                            .child(progress(theme, demo_progress_val)),
                    )
                    .child(progress_ring(theme, demo_progress_val)),
            )
            .child(
                row()
                    .w_full()
                    .gap(16.0)
                    .flex_wrap()
                    .align_center()
                    .justify_between()
                    .child(switch(theme, "Spring-animated toggle thumb", spring_switch))
                    .child(spinner_animated(
                        theme,
                        "Orbiting SDF loader",
                        loaders_active,
                    ))
                    .child(
                        text_reactive(move || {
                            if animations_playing.get() {
                                String::from("Loaders: Running")
                            } else {
                                String::from("Loaders: Paused (0.0% CPU)")
                            }
                        })
                        .font_size(12.0)
                        .font_family("monospace")
                        .bind_text_color(move || theme.get().text_muted),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(skeleton_shimmer(
                        theme,
                        Length::Percent(0.88),
                        12.0,
                        6.0,
                        loaders_active,
                    ))
                    .child(skeleton_shimmer(
                        theme,
                        Length::Percent(0.58),
                        12.0,
                        6.0,
                        loaders_active,
                    )),
            ),
    );

    // ---- Left Card: Search, Chips, Stepper & Star Rating ----
    let inputs_extra_card = card(
        theme,
        Some("Search, Filter Chips, Stepper & Rating"),
        col()
            .w_full()
            .gap(12.0)
            .child(search_input(
                theme,
                "Filter components, shortcuts, or tokens...",
                search_query,
            ))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .flex_wrap()
                    .align_center()
                    .child(chip(theme, "Vulkan 1.3", chip_vulkan, None))
                    .child(chip(theme, "Wayland", chip_wayland, None))
                    .child(chip(theme, "OKLCH", chip_oklch, None))
                    .child(chip(theme, "DMA-BUF", chip_dmabuf, None))
                    .child(
                        row()
                            .visible_when(move || chip_removable_visible.get())
                            .child(chip(
                                theme,
                                "Dismissible Tag",
                                chip_removable_selected,
                                Some(Rc::new(move || chip_removable_visible.set(false))),
                            )),
                    ),
            )
            .child(divider(theme, Some("Numeric & Feedback Controls")))
            .child(number_stepper(
                theme,
                "Render Worker Threads",
                worker_threads,
                1,
                32,
                1,
            ))
            .child(rating(theme, "UI Responsiveness", star_rating, 5)),
    );

    // ---- Right Card: Avatars, Breadcrumb, Pagination & Alert Callouts ----
    let nav_extra_card = card(
        theme,
        Some("Avatars, Navigation & Semantic Alerts"),
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .flex_wrap()
                    .align_center()
                    .child(avatar(theme, "KR", 255.0, 40.0, Some(AvatarStatus::Online)))
                    .child(avatar(theme, "AL", 165.0, 40.0, Some(AvatarStatus::Away)))
                    .child(avatar(theme, "MX", 350.0, 40.0, Some(AvatarStatus::Busy)))
                    .child(avatar(
                        theme,
                        "ZN",
                        45.0,
                        40.0,
                        Some(AvatarStatus::Offline),
                    ))
                    .child(
                        col()
                            .gap(2.0)
                            .child(
                                text("Presence Avatars")
                                    .font_size(13.0)
                                    .font_weight(650)
                                    .bind_text_color(move || theme.get().text),
                            )
                            .child(
                                text("Online · Away · Busy · Offline")
                                    .font_size(11.5)
                                    .bind_text_color(move || theme.get().text_muted),
                            ),
                    ),
            )
            .child(divider(theme, None))
            .child(breadcrumb(
                theme,
                vec![
                    (
                        String::from("Home"),
                        Rc::new(move || toast_bc_home("Navigated to Home", ToastTone::Info)),
                    ),
                    (
                        String::from("Design System"),
                        Rc::new(move || {
                            toast_bc_ws("Navigated to Design System", ToastTone::Info);
                        }),
                    ),
                    (String::from("Motion & Extras"), Rc::new(|| {})),
                ],
            ))
            .child(
                row()
                    .w_full()
                    .align_center()
                    .justify_between()
                    .flex_wrap()
                    .gap(8.0)
                    .child(pagination(theme, current_page, 5))
                    .child(
                        text_reactive(move || format!("Page {} of 5", current_page.get()))
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text_muted),
                    ),
            )
            .child(divider(theme, Some("Semantic Callouts")))
            .child(alert_banner(
                theme,
                ToastTone::Success,
                "Reactive Light & Dark Hover Fixed",
                "Hover/active fills and text inputs now update live across Light, Dark, HC, and Hues.",
                Some(success_alert_open),
            ))
            .child(alert_banner(
                theme,
                ToastTone::Info,
                "Zero Idle CPU Motion",
                "Springs settle cleanly and continuous loaders pause immediately on demand.",
                Some(info_alert_open),
            )),
    );

    col()
        .w_full()
        .gap(14.0)
        .child(stats_row)
        .child(motion_card)
        .child(adaptive_split(14.0, inputs_extra_card, nav_extra_card))
}
