//! Bottom panel (Problems / Output / Metrics) powered by `ui/bottom_panel.iney` + `PanelTab`.

use iney::prelude::*;

use crate::components::PanelTab;
use crate::workspace::{BottomTab, Workspace};

pub fn build_bottom_panel(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let tab = ws.bottom_tab;
    let telemetry = ctx.telemetry();

    let problems_body = build_problems_list(theme, ws, tab, ws.bottom_open);
    let output_body = build_output_list(theme, ws.output_log, tab, ws.bottom_open);
    let terminal_body = crate::terminal::view::build_terminal_pane(theme, ws);

    include_ui!("../../ui/bottom_panel.iney")
}

fn build_problems_list(
    theme: Theme,
    ws: &Workspace,
    tab: Signal<BottomTab>,
    bottom_open: Signal<bool>,
) -> View {
    let ws_prob = ws.clone();
    let active_id = ws.active_id;
    let tabs_rev = ws.tabs_revision;
    scroll_y()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(8.0)
        .gap(4.0)
        .visible_when(move || tab.get() == BottomTab::Problems)
        .bind_children(
            move || {
                if !bottom_open.get() || tab.get() != BottomTab::Problems {
                    return None;
                }
                Some((active_id.get(), tabs_rev.get()))
            },
            move |state| {
                let Some((active, _)) = state else {
                    return Vec::new();
                };
                let Some(buf) = active.and_then(|id| ws_prob.buffers.borrow().get(&id).cloned())
                else {
                    return vec![
                        text_reactive(move || t("panel.no_problems"))
                            .font_size(12.0)
                            .bind_text_color(move || theme.get().text_muted),
                    ];
                };
                let diags = buf.editor.diagnostics();
                if diags.is_empty() {
                    return vec![
                        ui! {
                            row(gap = 7px, px = 6px, py = 4px, align = center)
                                icon(Check, size = 13.5px, color = @theme.get().success)
                                text(@t("panel.no_problems"), font_size = 12px, trim_text_box = true, color = @theme.get().text_muted)
                        },
                    ];
                }
                diags
                    .into_iter()
                    .map(|d| {
                        let (line, col) = buf
                            .editor
                            .with_doc(|doc| doc.byte_to_line_col(d.range.start));
                        let ed = buf.editor.clone();
                        let byte_start = d.range.start;
                        let sev = d.severity;
                        let sev_icon = match sev {
                            DiagnosticSeverity::Error => Icon::ErrorCircle,
                            DiagnosticSeverity::Warning => Icon::WarningTriangle,
                            DiagnosticSeverity::Info | DiagnosticSeverity::Hint => Icon::InfoCircle,
                        };
                        let loc = format!("Ln {}, Col {}", line + 1, col + 1);
                        let aria = format!("Jump to diagnostic line {}", line + 1);
                        let msg = d.message;
                        ui! {
                            row(
                                w = 100%,
                                px = 10px,
                                py = 6px,
                                gap = 10px,
                                rounded = 6px,
                                align = center,
                                justify = between,
                                cursor = pointer,
                                role = button,
                                aria_label = aria,
                                hover_bg = @theme.get().surface_hover,
                                @click = ed.jump_to_byte(byte_start),
                            )
                                row(gap = 8px, align = center)
                                    icon(
                                        sev_icon,
                                        size = 14px,
                                        color = @{
                                            let t = theme.get();
                                            match sev {
                                                DiagnosticSeverity::Error => t.danger,
                                                DiagnosticSeverity::Warning => t.warning,
                                                DiagnosticSeverity::Info | DiagnosticSeverity::Hint => t.accent,
                                            }
                                        },
                                    )
                                    text(msg, font_size = 12.5px, trim_text_box = true, color = @theme.get().text)
                                text(loc, font_size = 11.5px, font_family = "monospace", trim_text_box = true, color = @theme.get().text_muted)
                        }
                    })
                    .collect()
            },
        )
}

fn build_output_list(
    theme: Theme,
    log_sig: Signal<Vec<String>>,
    tab: Signal<BottomTab>,
    bottom_open: Signal<bool>,
) -> View {
    scroll_y()
        .w_full()
        .flex_grow(1.0)
        .min_h(0.0)
        .p(10.0)
        .gap(4.0)
        .visible_when(move || tab.get() == BottomTab::Output)
        .bind_children(
            move || {
                if !bottom_open.get() || tab.get() != BottomTab::Output {
                    return None;
                }
                Some(log_sig.get())
            },
            move |state| {
                let Some(lines) = state else {
                    return Vec::new();
                };
                lines
                    .into_iter()
                    .rev()
                    .map(|line| {
                        text(line)
                            .font_size(12.0)
                            .font_family("monospace")
                            .bind_text_color(move || theme.get().text_muted)
                    })
                    .collect()
            },
        )
}
