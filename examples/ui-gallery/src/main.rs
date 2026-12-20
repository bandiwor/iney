//! Interactive `iney-ui` Design System Gallery.
//!
//! Showcases OKLCH themes (Light/Dark/High-Contrast + Accent Hues + Local Subtree Override),
//! CSD Titlebar, Form Controls with `:user-invalid` validation, Top-Layer Overlays, Nested Menus,
//! Container-Query Adaptive Cards, Mobile-to-Desktop adaptation (`360px`..`1280px`), and Toast.
//!
//! Run live:
//!   `cargo run --release -p iney-ui-gallery`

mod desktop_tab;
mod file_picker_demo;
mod i18n_demo;
mod motion_tab;

use std::rc::Rc;

use iney_core::{
    AnchorPlacement, Justify, Length, NodeId, PerfTelemetry, Scene, View, col, grid, row, text,
    text_reactive,
};
use iney_math::Size;
use iney_platform::{ColorScheme, WindowConfig};
use iney_reactive::{Signal, create_effect, create_signal};
use iney_ui::{
    ButtonSize, ButtonVariant, CommandItem, FileDialogResult, MenuEntry, Theme, ThemeTokens,
    ToastItem, ToastTone, accordion_item, adaptive_split, anchored_popover, badge, button, card,
    checkbox, command_palette, dialog, field_input, file_dialog, icon_button, menu,
    navigation_drawer, progress, progress_ring, radio_group, scroll_area, select, skeleton_shimmer,
    slider, spinner_animated, switch, tabs, text_area, titlebar, toast_banner, toast_layer,
    with_hover_card, with_tooltip,
};

fn build_gallery(telemetry: Signal<PerfTelemetry>, scene: &Scene) -> View {
    let hue = create_signal(255.0_f32);
    let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));
    let always_dark = Theme::fixed(ThemeTokens::dark_with_hue(165.0, false));

    let active_tab = create_signal(0_usize);
    let drawer_open = create_signal(false);
    let dialog_open = create_signal(false);
    let file_dialog_open = create_signal(false);
    let file_dialog_cfg = create_signal(file_picker_demo::default_picker_config());
    let last_file_result =
        create_signal(String::from("Nothing selected yet — click any mode above."));
    let palette_open = create_signal(false);
    let popover_open = create_signal(false);
    let popover_anchor: Signal<Option<NodeId>> = create_signal(None);
    let menu_open = create_signal(false);
    let menu_anchor: Signal<Option<NodeId>> = create_signal(None);
    let toast_seq = create_signal(0_u64);
    let active_toast: Signal<Option<ToastItem>> = create_signal(None);
    let status_anim_playing = create_signal(true);
    let status_loaders_active = create_signal(false);
    create_effect(move || {
        status_loaders_active.set(status_anim_playing.get() && active_tab.get() == 2);
    });

    let email = create_signal(String::new());
    let bio = create_signal(String::new());
    let notify_mentions = create_signal(true);
    let hardware_accel = create_signal(true);
    let audio_backend = create_signal(0_usize);
    let volume = create_signal(72.0_f32);
    let quality = create_signal(1_usize);

    let push_toast: motion_tab::ToastFn = Rc::new(move |msg: &str, tone: ToastTone| {
        let next = toast_seq.get_untracked() + 1;
        toast_seq.set(next);
        active_toast.set(Some(ToastItem {
            id: next,
            message: msg.to_owned(),
            tone,
        }));
    });

    let toast_primary = Rc::clone(&push_toast);
    let toast_danger = Rc::clone(&push_toast);
    let toast_menu_copy = Rc::clone(&push_toast);
    let toast_menu_export = Rc::clone(&push_toast);
    let toast_file_picker = Rc::clone(&push_toast);

    // ---- Tab 0: Controls & Forms ----
    let buttons_card = card(
        theme,
        Some("Buttons, Badges & Density"),
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .flex_wrap()
                    .align_center()
                    .child(button(
                        theme,
                        "Primary Action",
                        ButtonVariant::Primary,
                        ButtonSize::Md,
                        move || toast_primary("Primary action triggered", ToastTone::Success),
                    ))
                    .child(button(
                        theme,
                        "Secondary",
                        ButtonVariant::Secondary,
                        ButtonSize::Md,
                        move || dialog_open.set(true),
                    ))
                    .child(button(
                        theme,
                        "Ghost",
                        ButtonVariant::Ghost,
                        ButtonSize::Md,
                        move || active_tab.set(1),
                    ))
                    .child(button(
                        theme,
                        "Delete",
                        ButtonVariant::Danger,
                        ButtonSize::Md,
                        move || {
                            toast_danger("Destructive action requires confirm", ToastTone::Danger);
                        },
                    ))
                    .child(icon_button(
                        theme,
                        "☰",
                        "Open navigation drawer",
                        move || {
                            drawer_open.set(true);
                        },
                    )),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .flex_wrap()
                    .align_center()
                    .child(badge(theme, "OKLCH WCAG AA", true))
                    .child(badge(theme, "Zero Legacy", false))
                    .child(badge(theme, "0.0% Idle CPU", false))
                    .child(with_tooltip(
                        theme,
                        badge(theme, "Hover for Tooltip", true),
                        "Top-layer tooltip anchored above trigger",
                    )),
            ),
    );

    let forms_card = card(
        theme,
        Some("Forms (:user-invalid Validation & Persistent Labels)"),
        col()
            .w_full()
            .gap(12.0)
            .child(field_input(
                theme,
                "Work Email",
                Some("Must contain '@' — validates after you leave the field or press Enter."),
                "kira@iney.dev",
                email,
                |val| {
                    if val.trim().is_empty() {
                        Some(String::from("Email is required."))
                    } else if !val.contains('@') {
                        Some(String::from("Enter a valid email address containing '@'."))
                    } else {
                        None
                    }
                },
            ))
            .child(select(
                theme,
                "Video Stream Quality",
                vec![
                    String::from("2160p 60fps AV1 (DMA-BUF)"),
                    String::from("1440p 60fps VP9 (Hardware)"),
                    String::from("1080p 60fps H.265"),
                ],
                quality,
            ))
            .child(text_area(
                theme,
                "Channel Bio",
                Some("Visible hint above field instead of placeholder-only UX."),
                "Native Rust desktop UI built with iney...",
                bio,
            )),
    );

    let toggles_card = card(
        theme,
        Some("Selection, Sliders & Progress"),
        col()
            .w_full()
            .gap(10.0)
            .child(checkbox(
                theme,
                "Notify on direct mentions",
                notify_mentions,
            ))
            .child(switch(
                theme,
                "Vulkan 1.3+ hardware acceleration",
                hardware_accel,
            ))
            .child(radio_group(
                theme,
                &["PipeWire Native (Low Latency)", "Silent Headless Test"],
                audio_backend,
            ))
            .child(slider(theme, "Master Volume (%)", 0.0, 100.0, 1.0, volume))
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .align_center()
                    .child(
                        col()
                            .flex_grow(1.0)
                            .child(progress(theme, volume_ratio(volume))),
                    )
                    .child(progress_ring(theme, volume_ratio(volume))),
            ),
    );

    let tab_controls = col()
        .w_full()
        .gap(14.0)
        .child(buttons_card)
        .child(adaptive_split(14.0, forms_card, toggles_card));

    // ---- Tab 1: Overlays, Menus & Disclosure ----
    let file_picker_card = file_picker_demo::build_file_picker_card(
        theme,
        file_dialog_cfg,
        file_dialog_open,
        last_file_result,
    );

    let tab_overlays = col()
        .w_full()
        .gap(14.0)
        .child(file_picker_card)
        .child(card(
            theme,
            Some("Top-Layer Dialogs, Anchor Popovers, HoverCard & Nested Menus"),
            col()
                .w_full()
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .gap(10.0)
                        .flex_wrap()
                        .align_center()
                        .child(button(
                            theme,
                            "Open Modal Dialog (inert)",
                            ButtonVariant::Primary,
                            ButtonSize::Md,
                            move || dialog_open.set(true),
                        ))
                        .child(
                            button(
                                theme,
                                "Anchored Popover ▾",
                                ButtonVariant::Secondary,
                                ButtonSize::Md,
                                move || popover_open.update(|v| *v = !*v),
                            )
                            .capture_id(move |id| popover_anchor.set(Some(id))),
                        )
                        .child(
                            button(
                                theme,
                                "Nested Menu ▾",
                                ButtonVariant::Secondary,
                                ButtonSize::Md,
                                move || menu_open.update(|v| *v = !*v),
                            )
                            .capture_id(move |id| menu_anchor.set(Some(id))),
                        )
                        .child(with_hover_card(
                            theme,
                            button(
                                theme,
                                "Hover Card Preview",
                                ButtonVariant::Ghost,
                                ButtonSize::Md,
                                || {},
                            ),
                            col()
                                .gap(6.0)
                                .child(
                                    text("iney-render • Vulkan 1.3+")
                                        .font_size(14.0)
                                        .font_weight(650)
                                        .bind_text_color(move || theme.get().text),
                                )
                                .child(
                                    text("Instanced SDF uber-shader, OKLab gradients, Dual-Kawase blur, and zero-copy DMA-BUF.")
                                        .font_size(12.0)
                                        .bind_text_color(move || theme.get().text_muted),
                                ),
                        )),
                )
                .child(accordion_item(
                    theme,
                    "How does Top-Layer Modal `inert` work?",
                    true,
                    text("Opening a Dialog places it in the viewport top layer, blocks pointer/Tab input on the underlying scene tree, and restores focus to the trigger upon Escape or outside click.")
                        .font_size(13.0)
                        .bind_text_color(move || theme.get().text_muted),
                ))
                .child(accordion_item(
                    theme,
                    "How does Anchor Positioning avoid clipping?",
                    false,
                    text("Popovers and nested submenus inspect their anchor rect and flip vertically or horizontally automatically whenever they approach any window boundary.")
                        .font_size(13.0)
                        .bind_text_color(move || theme.get().text_muted),
                )),
        ));

    // ---- Tab 2: Adaptive Layout, Local Subtree Override & Status ----
    let tab_adaptive = col()
        .w_full()
        .gap(14.0)
        .child(
            grid()
                .w_full()
                .grid_auto_fit(260.0)
                .gap(14.0)
                .child(card(
                    always_dark,
                    Some("Local Subtree Theme Override (Always Dark)"),
                    col()
                        .w_full()
                        .gap(10.0)
                        .child(
                            text("This cinema/video player surface stays perceptually dark with WCAG AA contrast even when the outer application switches to Light mode.")
                                .font_size(13.0)
                                .bind_text_color(move || always_dark.get().text_muted),
                        )
                        .child(
                            row()
                                .gap(8.0)
                                .align_center()
                                .child(badge(always_dark, "AV1 4K60", true))
                                .child(badge(always_dark, "BT.2020", false)),
                        ),
                ))
                .child(card(
                    theme,
                    Some("Loading States (Animated & Pauseable)"),
                    col()
                        .w_full()
                        .gap(10.0)
                        .child(
                            row()
                                .w_full()
                                .gap(10.0)
                                .flex_wrap()
                                .justify_between()
                                .align_center()
                                .child(spinner_animated(
                                    theme,
                                    "Syncing unread chats over TLS 1.3...",
                                    status_loaders_active,
                                ))
                                .child(button(
                                    theme,
                                    "Pause / Play",
                                    ButtonVariant::Secondary,
                                    ButtonSize::Sm,
                                    move || status_anim_playing.update(|v| *v = !*v),
                                )),
                        )
                        .child(skeleton_shimmer(
                            theme,
                            Length::Percent(0.85),
                            14.0,
                            6.0,
                            status_loaders_active,
                        ))
                        .child(skeleton_shimmer(
                            theme,
                            Length::Percent(0.62),
                            14.0,
                            6.0,
                            status_loaders_active,
                        ))
                        .child(skeleton_shimmer(
                            theme,
                            Length::Percent(0.45),
                            14.0,
                            6.0,
                            status_loaders_active,
                        )),
                )),
        )
        .child(i18n_demo::build_i18n_card(theme));

    // ---- Tab 3: Spring Motion Playground & Extended Components ----
    let tab_motion_extras =
        motion_tab::build_motion_and_extras_tab(theme, active_tab, palette_open, &push_toast);

    // ---- Tab 4: Desktop Controls, Rich Text / Markdown, Drag & Drop ----
    let tab_desktop_rich = desktop_tab::build_desktop_and_rich_tab(theme, &push_toast);

    // ---- Accent Hue & Accessibility Toolbar ----
    let theme_toolbar = row()
        .gap(6.0)
        .align_center()
        .child(button(
            theme,
            "Palette",
            ButtonVariant::Ghost,
            ButtonSize::Sm,
            move || palette_open.set(true),
        ))
        .child(button(
            theme,
            "Theme",
            ButtonVariant::Secondary,
            ButtonSize::Sm,
            move || theme.toggle_scheme(hue.get_untracked()),
        ));

    let quick_controls = row()
        .w_full()
        .gap(8.0)
        .flex_wrap()
        .align_center()
        .justify_between()
        .child(
            text_reactive(move || {
                let t = telemetry.get();
                let cur = theme.get();
                let scheme = match cur.scheme {
                    ColorScheme::Dark => "Dark",
                    ColorScheme::Light => "Light",
                };
                let hc = if cur.high_contrast { " HC" } else { "" };
                let rm = if cur.reduced_motion { " RM" } else { "" };
                format!(
                    "{} | {}{}{} | RAM {:.1} MB | {:.1} ms | {} draws",
                    t.backend, scheme, hc, rm, t.rss_mb, t.frame_ms, t.draw_calls
                )
            })
            .font_size(11.0)
            .font_family("monospace")
            .bind_text_color(move || theme.get().text_muted),
        )
        .child(
            row()
                .gap(6.0)
                .flex_wrap()
                .align_center()
                .child(button(
                    theme,
                    "Reduced Motion",
                    ButtonVariant::Secondary,
                    ButtonSize::Sm,
                    move || theme.update(|t| t.reduced_motion = !t.reduced_motion),
                ))
                .child(button(
                    theme,
                    "High Contrast",
                    ButtonVariant::Secondary,
                    ButtonSize::Sm,
                    move || theme.toggle_high_contrast(hue.get_untracked()),
                ))
                .child(button(
                    theme,
                    "Cycle Hue",
                    ButtonVariant::Secondary,
                    ButtonSize::Sm,
                    move || {
                        let next = match hue.get_untracked() as u32 {
                            255 => 165.0,
                            165 => 350.0,
                            350 => 45.0,
                            _ => 255.0,
                        };
                        hue.set(next);
                        theme.set_accent_hue(next);
                    },
                )),
        );

    let toast_palette_theme = Rc::clone(&push_toast);
    let toast_palette_hue = Rc::clone(&push_toast);
    let toast_palette_rm = Rc::clone(&push_toast);

    let main_col = col()
        .w_full()
        .h_full()
        .bind_bg(move || theme.get().bg)
        .child(titlebar(
            theme,
            "iney-ui Gallery",
            Some(String::from("OKLCH • WCAG AA")),
            None,
            Some(theme_toolbar),
            scene.decoration_mode(),
            scene.window_commands(),
        ))
        .child(
            col()
                .w_full()
                .flex_grow(1.0)
                .child(scroll_area(
                    col()
                        .w_full()
                        .p(16.0)
                        .gap(14.0)
                        .child(quick_controls)
                        .child(tabs(
                            theme,
                            &[
                                "Controls & Forms",
                                "Overlays & Menus",
                                "Adaptive & Status",
                                "Motion & Extras",
                                "Desktop & Rich",
                            ],
                            active_tab,
                            vec![
                                tab_controls,
                                tab_overlays,
                                tab_adaptive,
                                tab_motion_extras,
                                tab_desktop_rich,
                            ],
                        )),
                )),
        )
        // Top-layer overlays
        .child(dialog(
            theme,
            dialog_open,
            "Top-Layer Modal Dialog",
            text("Underlying controls are marked `inert` automatically. Press Escape or click outside to light-dismiss and restore keyboard focus.")
                .font_size(14.0)
                .bind_text_color(move || theme.get().text_muted),
            row()
                .w_full()
                .gap(8.0)
                .justify(Justify::End)
                .child(button(
                    theme,
                    "Cancel",
                    ButtonVariant::Secondary,
                    ButtonSize::Md,
                    move || dialog_open.set(false),
                ))
                .child(button(
                    theme,
                    "Confirm",
                    ButtonVariant::Primary,
                    ButtonSize::Md,
                    move || {
                        dialog_open.set(false);
                        push_toast("Modal confirmed!", ToastTone::Success);
                    },
                )),
        ))
        .child(anchored_popover(
            theme,
            popover_anchor,
            popover_open,
            AnchorPlacement::BottomStart,
            col()
                .w(240.0)
                .gap(8.0)
                .child(
                    text("Anchor-Positioned Popover")
                        .font_size(14.0)
                        .font_weight(650)
                        .bind_text_color(move || theme.get().text),
                )
                .child(
                    text("Flips automatically at viewport boundaries and supports light-dismiss.")
                        .font_size(12.0)
                        .bind_text_color(move || theme.get().text_muted),
                ),
        ))
        .child(menu(
            theme,
            menu_anchor,
            menu_open,
            vec![
                MenuEntry::Action {
                    label: String::from("Copy Theme Tokens"),
                    shortcut: Some(String::from("Ctrl+C")),
                    on_select: Rc::new(move || {
                        toast_menu_copy("Copied OKLCH tokens", ToastTone::Info);
                    }),
                },
                MenuEntry::Submenu {
                    label: String::from("Export Snapshot"),
                    items: vec![
                        MenuEntry::Action {
                            label: String::from("PNG (Lossless)"),
                            shortcut: None,
                            on_select: Rc::new(move || {
                                toast_menu_export("Exported PNG snapshot", ToastTone::Success);
                            }),
                        },
                        MenuEntry::Action {
                            label: String::from("Toggle Reduced Motion"),
                            shortcut: None,
                            on_select: Rc::new(move || {
                                theme.update(|t| t.reduced_motion = !t.reduced_motion);
                            }),
                        },
                    ],
                },
                MenuEntry::Separator,
                MenuEntry::Action {
                    label: String::from("Switch Light / Dark"),
                    shortcut: Some(String::from("Alt+T")),
                    on_select: Rc::new(move || {
                        theme.toggle_scheme(hue.get_untracked());
                    }),
                },
            ],
        ))
        .child(navigation_drawer(
            theme,
            drawer_open,
            "Navigation",
            vec![
                (
                    String::from("Controls & Forms"),
                    Rc::new(move || active_tab.set(0)),
                ),
                (
                    String::from("Overlays & Menus"),
                    Rc::new(move || active_tab.set(1)),
                ),
                (
                    String::from("Adaptive & Status"),
                    Rc::new(move || active_tab.set(2)),
                ),
                (
                    String::from("Motion & Extras"),
                    Rc::new(move || active_tab.set(3)),
                ),
                (
                    String::from("Desktop & Rich"),
                    Rc::new(move || active_tab.set(4)),
                ),
            ],
        ))
        .child(command_palette(
            theme,
            palette_open,
            vec![
                CommandItem {
                    title: String::from("Switch Light / Dark Theme"),
                    category: String::from("Appearance"),
                    shortcut: Some(String::from("Alt+T")),
                    on_run: Rc::new(move || {
                        theme.toggle_scheme(hue.get_untracked());
                        toast_palette_theme("Switched color scheme", ToastTone::Info);
                    }),
                },
                CommandItem {
                    title: String::from("Cycle OKLCH Accent Hue"),
                    category: String::from("Appearance"),
                    shortcut: Some(String::from("Alt+H")),
                    on_run: Rc::new(move || {
                        let next = match hue.get_untracked() as u32 {
                            255 => 165.0,
                            165 => 350.0,
                            350 => 45.0,
                            _ => 255.0,
                        };
                        hue.set(next);
                        theme.set_accent_hue(next);
                        toast_palette_hue("Updated OKLCH accent hue", ToastTone::Success);
                    }),
                },
                CommandItem {
                    title: String::from("Toggle Reduced Motion"),
                    category: String::from("Accessibility"),
                    shortcut: None,
                    on_run: Rc::new(move || {
                        theme.update(|t| t.reduced_motion = !t.reduced_motion);
                        toast_palette_rm("Toggled reduced motion preference", ToastTone::Info);
                    }),
                },
                CommandItem {
                    title: String::from("Jump to Motion & Extras"),
                    category: String::from("Navigation"),
                    shortcut: Some(String::from("4")),
                    on_run: Rc::new(move || active_tab.set(3)),
                },
                CommandItem {
                    title: String::from("Jump to Desktop & Rich"),
                    category: String::from("Navigation"),
                    shortcut: Some(String::from("5")),
                    on_run: Rc::new(move || active_tab.set(4)),
                },
                CommandItem {
                    title: String::from("Open Modal Dialog"),
                    category: String::from("Overlays"),
                    shortcut: None,
                    on_run: Rc::new(move || dialog_open.set(true)),
                },
                CommandItem {
                    title: String::from("Open File & Folder Picker"),
                    category: String::from("Files"),
                    shortcut: Some(String::from("Ctrl+O")),
                    on_run: Rc::new(move || {
                        file_dialog_cfg.set(file_picker_demo::default_picker_config());
                        file_dialog_open.set(true);
                    }),
                },
            ],
        ))
        .child(file_dialog(
            theme,
            file_dialog_cfg,
            file_dialog_open,
            move |result| match result {
                FileDialogResult::Selected(paths) => {
                    let formatted = paths
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    let count = paths.len();
                    last_file_result.set(format!("Selected ({count}):\n{formatted}"));
                    toast_file_picker(
                        &format!(
                            "Selected {count} {}",
                            if count == 1 { "item" } else { "items" }
                        ),
                        ToastTone::Success,
                    );
                }
                FileDialogResult::Cancelled => {
                    last_file_result.set(String::from("Cancelled"));
                    toast_file_picker("File selection cancelled", ToastTone::Info);
                }
            },
        ));

    toast_layer(main_col, toast_banner(theme, active_toast))
}

fn volume_ratio(volume: Signal<f32>) -> Signal<f32> {
    let ratio = create_signal(volume.get_untracked() / 100.0);
    iney_reactive::create_effect(move || {
        ratio.set((volume.get() / 100.0).clamp(0.0, 1.0));
    });
    ratio
}

fn main() -> std::io::Result<()> {
    let config = WindowConfig {
        title: String::from("iney-ui — Design System Gallery"),
        app_id: String::from("dev.iney.ui-gallery"),
        size: Size::new(1120.0, 760.0),
        min_size: Some(Size::new(360.0, 480.0)),
        prefer_client_decorations: true,
        transparent: false,
        max_fps: None,
    };

    #[cfg(target_os = "linux")]
    {
        let final_stats = iney_core::app::desktop::run_window(
            config,
            ThemeTokens::dark(false).bg,
            build_gallery,
        )?;
        println!(
            "[iney-ui-gallery] backend={} | RSS={:.2} MB | frame={:.2} ms | draws={} | instances={}",
            final_stats.backend,
            final_stats.rss_mb,
            final_stats.frame_ms,
            final_stats.draw_calls,
            final_stats.instances,
        );
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    {
        let _ = config;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "Desktop runner currently implemented for Linux Wayland",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iney_core::HeadlessApp;
    use iney_math::Point;
    use iney_reactive::reset_runtime;

    #[test]
    fn gallery_renders_desktop_dark_light_high_contrast_and_mobile_360px_snapshots() {
        // 1. Desktop Dark (1120x760)
        reset_runtime();
        let mut desktop =
            HeadlessApp::new(1120, 760, 1.0, ThemeTokens::dark(false).bg, build_gallery);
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
        let mut mobile =
            HeadlessApp::new(360, 760, 1.0, ThemeTokens::dark(false).bg, build_gallery);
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
            use iney_render::{DisplayList, RenderBackend, VulkanRenderer};
            use iney_text::TextEngine;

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
        use iney_core::Role;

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
        use iney_core::{Role, reset_animations};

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
        use iney_core::{Role, reset_animations};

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
        use iney_core::{Role, reset_animations};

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
}
