//! Tab 2 of `iney-ui-gallery`: Adaptive Layout, Local Subtree Theme Override (Always Dark),
//! pauseable loading states, and the live `iney-i18n` showcase card.

use iney::core::{Length, View, col, grid, row, text};
use iney::reactive::{Signal, create_effect, create_signal};
use iney::ui::{
    ButtonSize, ButtonVariant, Theme, ThemeTokens, badge, button, card, skeleton_shimmer,
    spinner_animated,
};

use crate::i18n_demo;

pub fn build_adaptive_tab(theme: Theme, active_tab: Signal<usize>) -> View {
    let always_dark = Theme::fixed(ThemeTokens::dark_with_hue(165.0, false));
    let status_anim_playing = create_signal(true);
    let status_loaders_active = create_signal(false);
    create_effect(move || {
        status_loaders_active.set(status_anim_playing.get() && active_tab.get() == 2);
    });

    col()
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
        .child(i18n_demo::build_i18n_card(theme))
}
