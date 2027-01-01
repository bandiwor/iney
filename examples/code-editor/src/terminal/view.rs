//! Interactive multi-tab Terminal pane UI rendered inside the IDE bottom panel.

#[cfg(target_os = "linux")]
use std::rc::Rc;

#[cfg(target_os = "linux")]
use iney::platform::ImeEvent;
use iney::prelude::*;
#[cfg(target_os = "linux")]
use iney::text::RichTextPalette;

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
        let _ = (theme, bottom_open);
        ui! {
            row(w = 100%, grow, min_h = 0px, p = 16px, center, visible = @tab_sig.get() == BottomTab::Terminal)
                text(@t("panel.terminal_linux_only"), size = 12.5px, muted)
        }
    }

    #[cfg(target_os = "linux")]
    build_linux_terminal_pane(theme, ws, tab_sig, bottom_open)
}

#[cfg(target_os = "linux")]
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
                let cwd = root_dir.peek();
                let tab = mgr_lazy.ensure_tab(cwd.as_deref());
                tab.focus.focus();
            }
        });
    }

    let mgr_vp = mgr.clone();
    let active_sig = mgr.active_id;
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
                let mgr_btn = mgr_vp.clone();
                return ui! {
                    row(w = 100%, grow, min_h = 0px, center, gap = 10px, bg = $bg)
                        button(
                            @t("panel.terminal_new"), variant = secondary, size = sm,
                            aria_label = "New terminal tab",
                            @click = { let _ = mgr_btn.new_tab(root_dir.get().as_deref()); },
                        )
                };
            };
            build_terminal_viewport(theme, &mgr_vp, tab)
        },
    )
    .w_full()
    .flex_grow(1.0)
    .min_h(0.0)
    .clip();

    ui! {
        let mgr = mgr.clone()
        signal tab = tab_sig
        signal open = bottom_open
        signal active_id = mgr.active_id
        signal tabs_ver = mgr.tabs_version

        col(w = 100%, grow, min_h = 0px, visible = @tab == BottomTab::Terminal)
            row(
                w = 100%, h = 29px, px = 8px, gap = 6px, align = center, justify = between,
                bg = @$bg.mix_oklab($surface, 0.45),
            )
                row(grow, min_w = 0px, h = 100%, gap = 4px, align = center, clip)
                    @for (idx, term_tab, cur_active) in {
                        let _ = tabs_ver;
                        let act = active_id;
                        mgr.tabs_snapshot().into_iter().enumerate().map(move |(i, t)| (i, t, act))
                    } when open && tab == BottomTab::Terminal
                        @view build_terminal_tab_pill(&mgr, &term_tab, idx + 1, cur_active)
                row(gap = 2px, align = center)
                    tool_button(
                        Plus, aria_label = "New terminal",
                        tooltip = @t("panel.terminal_new"), tooltip_placement = top,
                        @click = { let _ = mgr.new_tab(root_dir.get().as_deref()); },
                    )
                    tool_button(
                        Refresh, aria_label = "Clear terminal",
                        tooltip = @t("panel.terminal_clear"), tooltip_placement = top,
                        @click = if let Some(t) = mgr.active_tab() {
                            t.clear();
                            t.focus.focus();
                        },
                    )
            hairline(alpha = 0.65)
            @view viewport_slot
    }
}

#[cfg(target_os = "linux")]
fn build_terminal_tab_pill(
    mgr: &TerminalManager,
    tab: &Rc<TerminalTab>,
    ordinal: usize,
    active_id: Option<u64>,
) -> View {
    let tab_id = tab.id;
    let is_active = active_id == Some(tab_id);
    let rev_sig = tab.revision;
    let exited_sig = tab.exited;

    ui! {
        let mgr = mgr.clone()
        let tab = Rc::clone(tab)
        signal exited = exited_sig
        signal rev = rev_sig

        row(
            h = 23px, max_w = 188px, padding = (0px, 4px, 0px, 7px), gap = 5px,
            rounded = 6px, align = center, clip, cursor = pointer, role = tab,
            aria_label = format!("Terminal {ordinal}"),
            bg = @if is_active { $surface_elevated } else { transparent },
            hover_bg = $surface_hover,
            border = @(1px, if is_active { $border_subtle } else { transparent }),
            @click = mgr.select_tab(tab_id),
        )
            icon(
                Terminal, size = 12.5px,
                color = @if exited { $text_muted.with_alpha(0.55) } else if is_active { $accent } else { $text_muted },
            )
            row(max_w = 130px, min_w = 0px, h = 100%, align = center, clip)
                text(
                    @{
                        let _ = rev;
                        let title = tab.display_title();
                        if exited { format!("{title} (exited)") } else { format!("{ordinal}: {title}") }
                    },
                    size = 11.5px, weight = if is_active { 600_u16 } else { 480_u16 },
                    ellipsis, trim,
                    color = @if is_active { $text } else { $text_muted },
                )
            pressable(
                size = 16px, rounded = 4px, center,
                aria_label = format!("Close terminal {ordinal}"),
                hover_bg = $surface_active,
                @click = mgr.close_tab(tab_id),
            )
                icon(Close, size = 10px, muted)
    }
}

#[cfg(target_os = "linux")]
fn build_terminal_viewport(theme: Theme, mgr: &TerminalManager, tab: Rc<TerminalTab>) -> View {
    let ws = use_context::<Workspace>();
    let rev_sig = tab.revision;
    let err_sig = tab.error;
    let focus_handle = tab.focus;

    ui! {
        let ws = ws.clone()
        let mgr = mgr.clone()
        let tab = tab
        state focused = true
        signal rev = rev_sig
        signal err = err_sig

        stack(
            w = 100%, grow, min_h = 0px, clip,
            cursor = text, role = text_input, aria_label = "Integrated terminal",
            focus_handle = focus_handle,
            bg = $bg, focus_ring = $focus_ring,
            @focus(_) = {
                focused = true;
                ws.active_pane.set(crate::workspace::WorkspacePane::Bottom);
            },
            @blur = focused = false,
            @pointer_event(_) = {
                ws.active_pane.set(crate::workspace::WorkspacePane::Bottom);
                tab.focus.focus();
            },
            @key_event(ev, kctx) = tab.handle_key_event(ev, kctx),
            @paste(txt) = tab.handle_paste(txt),
            @ime(ev) = if let ImeEvent::Commit(committed) = ev && !committed.is_empty() {
                tab.write_bytes(committed.as_bytes());
            },
            @wheel(ev) = {
                if ev.delta_y.abs() <= 0.01 {
                    return false;
                }
                tab.scroll_wheel(if ev.delta_y < 0.0 { 3_isize } else { -3_isize });
                true
            },
            @layout_size(sz) = {
                let inner_w = (sz.width - TERM_PAD_X * 2.0).max(TERM_CHAR_W * 10.0);
                let inner_h = (sz.height - TERM_PAD_Y * 2.0).max(TERM_LINE_H * 4.0);
                let cols = (inner_w / TERM_CHAR_W).floor() as usize;
                let rows = (inner_h / TERM_LINE_H).floor() as usize;
                mgr.record_viewport_size(cols, rows);
                tab.resize(cols, rows);
            },
        )
            col(full, padding = (TERM_PAD_Y, TERM_PAD_X, TERM_PAD_Y, TERM_PAD_X), gap = 0px, clip)
                @for (rt, rich_pal) in {
                    let _ = rev;
                    let is_focused = focused;
                    let t = theme.get();
                    let palette = TermPalette::for_theme(&t);
                    let rich_pal = RichTextPalette {
                        text: palette.default_fg,
                        selection: t.accent.with_alpha(0.32),
                        ..RichTextPalette::default()
                    };
                    tab.screen
                        .lock()
                        .map(|scr| scr.render_rich_rows(&palette, is_focused))
                        .unwrap_or_default()
                        .into_iter()
                        .map(move |rt| (rt, rich_pal))
                }
                    row(w = 100%, h = TERM_LINE_H, align = center, clip)
                        rich_text(
                            rt, palette = rich_pal,
                            non_selectable, mono, size = TERM_FONT_SIZE,
                            line_height = 1.25, nowrap, trim,
                        )
            row(w = 100%, px = 12px, py = 8px, visible = @err.is_some())
                text(@err.unwrap_or_default(), size = 12px, mono, color = $danger)
            row(full, p = 8px, align = start, justify = end, inert)
                row(
                    padding = (3px, 8px), rounded = 6px, align = center,
                    visible = @{
                        let _ = rev;
                        tab.screen.lock().is_ok_and(|scr| scr.scroll_offset() > 0)
                    },
                    bg = $surface_elevated.with_alpha(0.92),
                    border = (1px, $border_subtle),
                )
                    text(
                        @{
                            let _ = rev;
                            format!("↑ {}", tab.screen.lock().map_or(0, |scr| scr.scroll_offset()))
                        },
                        size = 11px, mono, trim, color = $accent,
                    )
    }
}
