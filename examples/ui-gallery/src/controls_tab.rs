//! Tab 0 of `iney-ui-gallery`: Buttons, Badges, Forms (`:user-invalid`), Selection, Sliders, and Progress.

use std::rc::Rc;

use iney::core::{View, col, row};
use iney::reactive::{Signal, create_effect, create_signal};
use iney::ui::{
    ButtonSize, ButtonVariant, Theme, ToastTone, adaptive_split, badge, button, card, checkbox,
    field_input, icon_button, progress, progress_ring, radio_group, select, slider, switch,
    text_area, with_tooltip,
};

use crate::motion_tab::ToastFn;

pub fn build_controls_tab(
    theme: Theme,
    active_tab: Signal<usize>,
    dialog_open: Signal<bool>,
    drawer_open: Signal<bool>,
    push_toast: &ToastFn,
) -> View {
    let email = create_signal(String::new());
    let bio = create_signal(String::new());
    let notify_mentions = create_signal(true);
    let hardware_accel = create_signal(true);
    let audio_backend = create_signal(0_usize);
    let volume = create_signal(72.0_f32);
    let quality = create_signal(1_usize);
    let vol_ratio = volume_ratio(volume);

    let toast_primary = Rc::clone(push_toast);
    let toast_danger = Rc::clone(push_toast);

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
                    .child(col().flex_grow(1.0).child(progress(theme, vol_ratio)))
                    .child(progress_ring(theme, vol_ratio)),
            ),
    );

    col()
        .w_full()
        .gap(14.0)
        .child(buttons_card)
        .child(adaptive_split(14.0, forms_card, toggles_card))
}

fn volume_ratio(volume: Signal<f32>) -> Signal<f32> {
    let ratio = create_signal((volume.get_untracked() / 100.0).clamp(0.0, 1.0));
    create_effect(move || {
        ratio.set((volume.get() / 100.0).clamp(0.0, 1.0));
    });
    ratio
}
