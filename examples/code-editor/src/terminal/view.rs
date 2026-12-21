//! Interactive multi-tab Terminal pane UI rendered inside the IDE bottom panel.

#[cfg(target_os = "linux")]
use std::rc::Rc;

#[cfg(target_os = "linux")]
use iney::platform::ImeEvent;
use iney::prelude::*;
#[cfg(target_os = "linux")]
use iney::text::{RichTextPalette, TextWrap};

#[cfg(target_os = "linux")]
use super::vt::TermPalette;
#[cfg(target_os = "linux")]
use super::{TerminalManager, TerminalTab};
use crate::workspace::{BottomTab, Workspace};

#[cfg(target_os = "linux")]
const TERM_FONT_SIZE: f32 = 12.5;
#[cfg(target_os = "linux")]
const TERM_LINE_H: f32 = 18.0;
#[cfg(target_os = "linux")]
const TERM_CHAR_W: f32 = TERM_FONT_SIZE * 0.602;
#[cfg(target_os = "linux")]
const TERM_PAD_X: f32 = 10.0;
#[cfg(target_os = "linux")]
const TERM_PAD_Y: f32 = 6.0;

/// Builds the full multi-tab terminal pane for `BottomTab::Terminal`.
pub fn build_terminal_pane(theme: Theme, ws: &Workspace) -> View {
    let tab_sig = ws.bottom_tab;
    let bottom_open = ws.bottom_open;

    #[cfg(not(target_os = "linux"))]
    {
        let _ = bottom_open;
        row()
            .w_full()
            .flex_grow(1.0)
            .min_h(0.0)
            .p(16.0)
            .align_center()
            .justify_center()
            .visible_when(move || tab_sig.get() == BottomTab::Terminal)
            .child(
                text_reactive(|| t("panel.terminal_linux_only"))
                    .font_size(12.5)
                    .bind_text_color(move || theme.get().text_muted),
            )
    }

    #[cfg(target_os = "linux")]
    build_linux_terminal_pane(theme, ws, tab_sig, bottom_open)
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_lines)]
fn build_linux_terminal_pane(
    theme: Theme,
    ws: &Workspace,
    tab_sig: Signal<BottomTab>,
    bottom_open: Signal<bool>,
) -> View {
    let mgr = ws.terminal.clone();
    let root_dir = ws.root_dir;

    // Lazily spawn the first shell only when the user actually opens the Terminal tab.
    {
        let mgr_lazy = mgr.clone();
        create_effect(move || {
            if bottom_open.get() && tab_sig.get() == BottomTab::Terminal {
                let cwd = root_dir.get_untracked();
                let tab = mgr_lazy.ensure_tab(cwd.as_deref());
                tab.focus.focus();
            }
        });
    }

    // 1. Mini terminal tab strip (`[ >_ zsh × ] [ >_ bash × ]   +  Clear`).
    let mgr_strip = mgr.clone();
    let mgr_new = mgr.clone();
    let mgr_clear = mgr.clone();
    let active_sig = mgr.active_id;
    let ver_sig = mgr.tabs_version;

    let tabs_strip = row()
        .w_full()
        .h(29.0)
        .px(8.0)
        .gap(6.0)
        .align_center()
        .justify_between()
        .bind_bg(move || theme.get().bg.mix_oklab(theme.get().surface, 0.45))
        .child(
            row()
                .flex_grow(1.0)
                .min_w(0.0)
                .h_full()
                .gap(4.0)
                .align_center()
                .clip()
                .bind_children(
                    move || {
                        if !bottom_open.get() || tab_sig.get() != BottomTab::Terminal {
                            return None;
                        }
                        Some((ver_sig.get(), active_sig.get()))
                    },
                    move |state| {
                        let Some((_, active_id)) = state else {
                            return Vec::new();
                        };
                        mgr_strip
                            .tabs_snapshot()
                            .into_iter()
                            .enumerate()
                            .map(|(idx, term_tab)| {
                                build_terminal_tab_pill(
                                    theme,
                                    &mgr_strip,
                                    &term_tab,
                                    idx + 1,
                                    active_id,
                                )
                            })
                            .collect()
                    },
                ),
        )
        .child(
            row()
                .gap(2.0)
                .align_center()
                .child(with_tooltip_reactive(
                    theme,
                    tool_button(theme, Icon::Plus, "New terminal", move || {
                        let cwd = root_dir.get_untracked();
                        let _ = mgr_new.new_tab(cwd.as_deref());
                    }),
                    || t("panel.terminal_new"),
                    TooltipConfig::new().top(),
                ))
                .child(with_tooltip_reactive(
                    theme,
                    tool_button(theme, Icon::Refresh, "Clear terminal", move || {
                        if let Some(tab) = mgr_clear.active_tab() {
                            tab.clear();
                            tab.focus.focus();
                        }
                    }),
                    || t("panel.terminal_clear"),
                    TooltipConfig::new().top(),
                )),
        );

    // 2. Active terminal interactive viewport (dynamic per active tab id).
    let mgr_vp = mgr.clone();
    let mgr_empty_new = mgr;
    let viewport_slot = dynamic_view(
        move || {
            if !bottom_open.get() || tab_sig.get() != BottomTab::Terminal {
                return None;
            }
            active_sig.get()
        },
        move |active_id| {
            let Some(tab) =
                active_id.and_then(|id| mgr_vp.tabs_snapshot().into_iter().find(|t| t.id == id))
            else {
                let mgr_btn = mgr_empty_new.clone();
                return row()
                    .w_full()
                    .flex_grow(1.0)
                    .min_h(0.0)
                    .align_center()
                    .justify_center()
                    .gap(10.0)
                    .bind_bg(move || theme.get().bg)
                    .child(
                        button(
                            theme,
                            t("panel.terminal_new"),
                            ButtonVariant::Secondary,
                            ButtonSize::Sm,
                            move || {
                                let cwd = root_dir.get_untracked();
                                let _ = mgr_btn.new_tab(cwd.as_deref());
                            },
                        )
                        .aria_label("New terminal tab"),
                    );
            };
            build_terminal_viewport(theme, &mgr_vp, tab)
        },
    )
    .w_full()
    .flex_grow(1.0)
    .min_h(0.0)
    .clip();

    col()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .visible_when(move || tab_sig.get() == BottomTab::Terminal)
        .child(tabs_strip)
        .child(
            row()
                .w_full()
                .h(1.0)
                .bind_bg(move || theme.get().border_subtle.with_alpha(0.65)),
        )
        .child(viewport_slot)
}

#[cfg(target_os = "linux")]
fn build_terminal_tab_pill(
    theme: Theme,
    mgr: &TerminalManager,
    tab: &Rc<TerminalTab>,
    ordinal: usize,
    active_id: Option<u64>,
) -> View {
    let tab_id = tab.id;
    let is_active = active_id == Some(tab_id);
    let mgr_sel = mgr.clone();
    let mgr_close = mgr.clone();
    let tab_title = Rc::clone(tab);
    let rev_sig = tab.revision;
    let exited_sig = tab.exited;

    row()
        .h(23.0)
        .max_w(188.0)
        .padding(Edges::new(0.0, 4.0, 0.0, 7.0))
        .gap(5.0)
        .rounded(6.0)
        .align_center()
        .clip()
        .cursor(CursorShape::Pointer)
        .role(Role::Tab)
        .aria_label(format!("Terminal {ordinal}"))
        .bind_bg(move || {
            let t = theme.get();
            if is_active {
                t.surface_elevated
            } else {
                Color::TRANSPARENT
            }
        })
        .bind_hover_bg(move || theme.get().surface_hover)
        .bind_border(1.0, move || {
            let t = theme.get();
            if is_active {
                t.border_subtle
            } else {
                Color::TRANSPARENT
            }
        })
        .on_click(move || mgr_sel.select_tab(tab_id))
        .child(icon_colored(Icon::Terminal, 12.5, move || {
            let t = theme.get();
            if exited_sig.get() {
                t.text_muted.with_alpha(0.55)
            } else if is_active {
                t.accent
            } else {
                t.text_muted
            }
        }))
        .child(
            row()
                .max_w(130.0)
                .min_w(0.0)
                .h_full()
                .align_center()
                .clip()
                .child(
                    text_reactive(move || {
                        let _ = rev_sig.get();
                        let title = tab_title.display_title();
                        if exited_sig.get() {
                            format!("{title} (exited)")
                        } else {
                            format!("{ordinal}: {title}")
                        }
                    })
                    .font_size(11.5)
                    .font_weight(if is_active { 600 } else { 480 })
                    .text_wrap(TextWrap::Ellipsis)
                    .trim_text_box()
                    .bind_text_color(move || {
                        let t = theme.get();
                        if is_active { t.text } else { t.text_muted }
                    }),
                ),
        )
        .child(
            row()
                .w(16.0)
                .h(16.0)
                .rounded(4.0)
                .align_center()
                .justify_center()
                .cursor(CursorShape::Pointer)
                .role(Role::Button)
                .aria_label(format!("Close terminal {ordinal}"))
                .bind_hover_bg(move || theme.get().surface_active)
                .on_click(move || mgr_close.close_tab(tab_id))
                .child(icon_muted(theme, Icon::Close, 10.0)),
        )
}

#[cfg(target_os = "linux")]
fn build_terminal_viewport(theme: Theme, mgr: &TerminalManager, tab: Rc<TerminalTab>) -> View {
    let focused_sig = create_signal(true);
    let rev_sig = tab.revision;
    let err_sig = tab.error;

    let mgr_resize = mgr.clone();

    let tab_rows = Rc::clone(&tab);
    let tab_key = Rc::clone(&tab);
    let tab_paste = Rc::clone(&tab);
    let tab_ime = Rc::clone(&tab);
    let tab_wheel = Rc::clone(&tab);
    let tab_resize = Rc::clone(&tab);
    let tab_click = Rc::clone(&tab);
    let tab_scroll_badge = Rc::clone(&tab);

    let rows_col = col()
        .w_full()
        .h_full()
        .padding(Edges::new(TERM_PAD_Y, TERM_PAD_X, TERM_PAD_Y, TERM_PAD_X))
        .gap(0.0)
        .clip()
        .bind_children(
            move || {
                let t = theme.get();
                (rev_sig.get(), focused_sig.get(), t.scheme, t.high_contrast)
            },
            move |(_, is_focused, _, _)| {
                let t = theme.get_untracked();
                let palette = TermPalette::for_theme(&t);
                let rich_pal = RichTextPalette {
                    text: palette.default_fg,
                    selection: t.accent.with_alpha(0.32),
                    ..RichTextPalette::default()
                };
                let rows = tab_rows
                    .screen
                    .lock()
                    .map(|scr| scr.render_rich_rows(&palette, is_focused))
                    .unwrap_or_default();

                rows.into_iter()
                    .map(|rt| {
                        row().w_full().h(TERM_LINE_H).align_center().clip().child(
                            rich_text(rt)
                                .non_selectable()
                                .rich_palette(rich_pal)
                                .font_family("monospace")
                                .font_size(TERM_FONT_SIZE)
                                .line_height(1.25)
                                .text_wrap(TextWrap::NoWrap)
                                .trim_text_box(),
                        )
                    })
                    .collect()
            },
        );

    let scroll_indicator = row()
        .padding(Edges::new(3.0, 8.0, 3.0, 8.0))
        .rounded(6.0)
        .align_center()
        .visible_when(move || {
            let _ = rev_sig.get();
            tab_scroll_badge
                .screen
                .lock()
                .is_ok_and(|scr| scr.scroll_offset() > 0)
        })
        .bind_bg(move || theme.get().surface_elevated.with_alpha(0.92))
        .bind_border(1.0, move || theme.get().border_subtle)
        .child(
            text_reactive(move || {
                let _ = rev_sig.get();
                let off = tab.screen.lock().map_or(0, |scr| scr.scroll_offset());
                format!("↑ {off}")
            })
            .font_size(11.0)
            .font_family("monospace")
            .trim_text_box()
            .bind_text_color(move || theme.get().accent),
        );

    let error_banner = row()
        .w_full()
        .px(12.0)
        .py(8.0)
        .visible_when(move || err_sig.get().is_some())
        .child(
            text_reactive(move || err_sig.get().unwrap_or_default())
                .font_size(12.0)
                .font_family("monospace")
                .bind_text_color(move || theme.get().danger),
        );

    stack()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .cursor(CursorShape::Text)
        .role(Role::TextInput)
        .aria_label("Integrated terminal")
        .focus_handle(tab_click.focus)
        .bind_bg(move || theme.get().bg)
        .bind_focus_ring(move || theme.get().focus_ring)
        .clip()
        .on_focus(move |_| focused_sig.set(true))
        .on_blur(move || focused_sig.set(false))
        .on_pointer_event(move |_| {
            tab_click.focus.focus();
        })
        .on_key_event(move |ev, kctx| tab_key.handle_key_event(ev, kctx))
        .on_paste(move |txt| tab_paste.handle_paste(txt))
        .on_ime(move |ev| {
            if let ImeEvent::Commit(committed) = ev
                && !committed.is_empty()
            {
                tab_ime.write_bytes(committed.as_bytes());
            }
        })
        .on_wheel_event(move |ev: WheelEvent| {
            if ev.delta_y.abs() <= 0.01 {
                return false;
            }
            let lines = if ev.delta_y < 0.0 { 3_isize } else { -3_isize };
            tab_wheel.scroll_wheel(lines);
            true
        })
        .on_layout_size(move |sz| {
            let inner_w = (sz.width - TERM_PAD_X * 2.0).max(TERM_CHAR_W * 10.0);
            let inner_h = (sz.height - TERM_PAD_Y * 2.0).max(TERM_LINE_H * 4.0);
            let cols = (inner_w / TERM_CHAR_W).floor() as usize;
            let rows = (inner_h / TERM_LINE_H).floor() as usize;
            mgr_resize.record_viewport_size(cols, rows);
            tab_resize.resize(cols, rows);
        })
        .child(rows_col)
        .child(error_banner)
        .child(
            row()
                .w_full()
                .h_full()
                .p(8.0)
                .align(Align::Start)
                .justify(Justify::End)
                .inert(true)
                .child(scroll_indicator),
        )
}
