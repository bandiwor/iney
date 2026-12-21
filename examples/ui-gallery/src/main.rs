//! Interactive `iney-ui` Design System Gallery.
//!
//! Showcases OKLCH themes (Light/Dark/High-Contrast + Accent Hues + Local Subtree Override),
//! CSD Titlebar, Form Controls with `:user-invalid` validation, Top-Layer Overlays, Nested Menus,
//! Container-Query Adaptive Cards, Mobile-to-Desktop adaptation (`360px`..`1280px`), and Toast.
//!
//! Run live:
//!   `cargo run --release -p iney-ui-gallery`

mod adaptive_tab;
mod controls_tab;
mod desktop_tab;
mod file_picker_demo;
mod i18n_demo;
mod motion_tab;
mod overlays_tab;
#[cfg(test)]
mod tests;

use std::rc::Rc;

use iney::core::{NodeId, PerfTelemetry, View, WindowCommandQueue, col, row, text_reactive};
use iney::platform::{ColorScheme, DecorationMode};
use iney::prelude::App;
use iney::reactive::{Signal, create_signal};
use iney::ui::{
    ButtonSize, ButtonVariant, Theme, ThemeTokens, ToastItem, ToastTone, button, scroll_area, tabs,
    titlebar, toast_banner, toast_layer,
};

use overlays_tab::{OverlaySignals, cycle_hue};

#[cfg(test)]
fn build_gallery(telemetry: Signal<PerfTelemetry>, scene: &iney::core::Scene) -> View {
    build_gallery_with(telemetry, scene.decoration_mode(), scene.window_commands())
}

fn build_gallery_with(
    telemetry: Signal<PerfTelemetry>,
    decoration_mode: DecorationMode,
    window_commands: WindowCommandQueue,
) -> View {
    let hue = create_signal(255.0_f32);
    let theme = Theme::new(ThemeTokens::dark_with_hue(255.0, false));

    let overlay_signals = OverlaySignals {
        active_tab: create_signal(0_usize),
        hue,
        drawer_open: create_signal(false),
        dialog_open: create_signal(false),
        file_dialog_open: create_signal(false),
        file_dialog_cfg: create_signal(file_picker_demo::default_picker_config()),
        last_file_result: create_signal(String::from(
            "Nothing selected yet — click any mode above.",
        )),
        palette_open: create_signal(false),
        popover_open: create_signal(false),
        popover_anchor: create_signal::<Option<NodeId>>(None),
        menu_open: create_signal(false),
        menu_anchor: create_signal::<Option<NodeId>>(None),
    };

    let toast_seq = create_signal(0_u64);
    let active_toast: Signal<Option<ToastItem>> = create_signal(None);
    let push_toast: motion_tab::ToastFn = Rc::new(move |msg: &str, tone: ToastTone| {
        let next = toast_seq.get_untracked() + 1;
        toast_seq.set(next);
        active_toast.set(Some(ToastItem {
            id: next,
            message: msg.to_owned(),
            tone,
        }));
    });

    let tab_controls = controls_tab::build_controls_tab(
        theme,
        overlay_signals.active_tab,
        overlay_signals.dialog_open,
        overlay_signals.drawer_open,
        &push_toast,
    );
    let tab_overlays = overlays_tab::build_overlays_tab(theme, overlay_signals);
    let tab_adaptive = adaptive_tab::build_adaptive_tab(theme, overlay_signals.active_tab);
    let tab_motion_extras = motion_tab::build_motion_and_extras_tab(
        theme,
        overlay_signals.active_tab,
        overlay_signals.palette_open,
        &push_toast,
    );
    let tab_desktop_rich = desktop_tab::build_desktop_and_rich_tab(theme, &push_toast);

    let theme_toolbar = row()
        .gap(6.0)
        .align_center()
        .child(button(
            theme,
            "Palette",
            ButtonVariant::Ghost,
            ButtonSize::Sm,
            move || overlay_signals.palette_open.set(true),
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
                    move || cycle_hue(theme, hue),
                )),
        );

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
            decoration_mode,
            window_commands,
        ))
        .child(
            col().w_full().flex_grow(1.0).child(scroll_area(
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
                        overlay_signals.active_tab,
                        vec![
                            tab_controls,
                            tab_overlays,
                            tab_adaptive,
                            tab_motion_extras,
                            tab_desktop_rich,
                        ],
                    )),
            )),
        );

    let with_overlays =
        overlays_tab::attach_overlays(main_col, theme, overlay_signals, &push_toast);

    toast_layer(with_overlays, toast_banner(theme, active_toast))
}

fn main() -> iney::Result<()> {
    let final_stats = App::new("dev.iney.ui-gallery")
        .title("iney-ui — Design System Gallery")
        .size(1120.0, 760.0)
        .min_size(360.0, 480.0)
        .clear_color(ThemeTokens::dark(false).bg)
        .run_view_with_stats(|ctx| {
            build_gallery_with(
                ctx.telemetry(),
                ctx.decoration_mode(),
                ctx.window_commands(),
            )
        })?;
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
