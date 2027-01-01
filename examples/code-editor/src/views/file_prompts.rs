//! Modal prompt dialogs for Explorer filesystem actions, LSP Symbol Rename, and unsaved
//! buffer close confirmation (Discard changes — Yes by default on Enter, Esc to cancel).

use iney::core::{SpringConfig, use_entry_spring};
use iney::prelude::*;

use crate::workspace::{FilePromptKind, Workspace};

fn is_confirm_only(kind: Option<&FilePromptKind>) -> bool {
    matches!(
        kind,
        Some(FilePromptKind::Delete(_) | FilePromptKind::ConfirmDiscardChanges { .. })
    )
}

fn is_danger_kind(kind: Option<&FilePromptKind>) -> bool {
    matches!(
        kind,
        Some(FilePromptKind::Delete(_) | FilePromptKind::ConfirmDiscardChanges { .. })
    )
}

pub fn build_file_prompt_modal(theme: Theme, ws: &Workspace, ctx: &AppContext) -> View {
    let open = ws.prompt_open;
    let kind_sig = ws.prompt_kind;
    let input_sig = ws.prompt_input;
    let err_sig = ws.prompt_error;
    let input_focus = ws.prompt_focus;
    let confirm_focus = ws.prompt_confirm_focus;

    let entry = use_entry_spring(
        SpringConfig::POPOVER,
        move || open.get(),
        move || theme.get().reduced_motion,
    );

    let ws_cancel = ws.clone();
    let ws_cancel_btn = ws.clone();
    let ws_submit_input = ws.clone();
    let ctx_submit_input = ctx.clone();
    let ws_submit_btn = ws.clone();
    let ctx_submit_btn = ctx.clone();

    modal_dialog(true, theme.get_untracked().scrim)
        .visible_when(move || open.get())
        .bind_modal_scrim(move || {
            let scrim = theme.get().scrim;
            let p = entry.get().clamp(0.0, 1.0);
            scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
        })
        .bind_opacity(move || 0.88 + 0.12 * entry.get().clamp(0.0, 1.0))
        .bind_transform(move || {
            if theme.get().reduced_motion {
                Transform2D::IDENTITY
            } else {
                let p = entry.get().clamp(0.0, 1.0);
                Transform2D::translate(0.0, (1.0 - p) * 5.0)
            }
        })
        .on_dismiss(move || ws_cancel.close_prompt())
        .w(430.0)
        .max_w(480.0)
        .p(16.0)
        .gap(12.0)
        .rounded(12.0)
        .shadow(28.0, 10.0, Color::BLACK.with_alpha(0.46))
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border)
        .child(
            text_reactive(move || match kind_sig.get() {
                Some(FilePromptKind::Rename(_)) => t("prompt.rename_title"),
                Some(FilePromptKind::NewFile(_)) => t("prompt.new_file_title"),
                Some(FilePromptKind::NewFolder(_)) => t("prompt.new_folder_title"),
                Some(FilePromptKind::Delete(_)) => t("prompt.delete_title"),
                Some(FilePromptKind::RenameSymbol { old_name, .. }) => {
                    format!("{}: {old_name}", t("prompt.rename_symbol_title"))
                }
                Some(FilePromptKind::ConfirmDiscardChanges { .. }) => t("prompt.discard_title"),
                None => String::new(),
            })
            .font_size(15.0)
            .font_weight(700)
            .bind_text_color(move || theme.get().text),
        )
        // Input box for Rename / New File / New Folder / Rename Symbol
        .child(
            row()
                .w_full()
                .h(34.0)
                .px(10.0)
                .rounded(8.0)
                .align_center()
                .visible_when(move || {
                    let k = kind_sig.get();
                    k.is_some() && !is_confirm_only(k.as_ref())
                })
                .bind_bg(move || theme.get().bg)
                .bind_border(1.0, move || theme.get().border_subtle)
                .child(
                    text_input("Name...")
                        .focus_handle(input_focus)
                        .autofocus(true)
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .font_size(13.0)
                        .trim_text_box()
                        .clip()
                        .aria_label("File action name input")
                        .bind_text(move || input_sig.get())
                        .bind_text_color(move || theme.get().text)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_text_change(move |txt| {
                            input_sig.set(txt.to_owned());
                            if err_sig.with_untracked(Option::is_some) {
                                err_sig.set(None);
                            }
                        })
                        .on_submit(move |_| {
                            let _ = ws_submit_input.submit_prompt(&ctx_submit_input);
                        }),
                ),
        )
        // Confirmation copy for Delete / Unsaved Buffer Discard
        .child(
            text_reactive(move || match kind_sig.get() {
                Some(FilePromptKind::Delete(path)) => {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .map_or_else(|| path.display().to_string(), str::to_owned);
                    format!("{} \"{name}\"?", t("prompt.delete_confirm"))
                }
                Some(FilePromptKind::ConfirmDiscardChanges { title, .. }) => {
                    format!("{} \"{title}\"?", t("prompt.discard_confirm"))
                }
                _ => String::new(),
            })
            .font_size(13.0)
            .visible_when(move || is_confirm_only(kind_sig.get().as_ref()))
            .bind_text_color(move || theme.get().text_muted),
        )
        // Inline error message
        .child(
            text_reactive(move || err_sig.get().unwrap_or_default())
                .font_size(12.0)
                .visible_when(move || err_sig.with(Option::is_some))
                .bind_text_color(move || theme.get().danger),
        )
        // Action buttons
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify(Justify::End)
                .align_center()
                .child(
                    row()
                        .h(32.0)
                        .px(14.0)
                        .rounded(7.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Cancel prompt")
                        .bind_bg(move || theme.get().surface_elevated)
                        .bind_hover_bg(move || theme.get().surface_hover)
                        .bind_border(1.0, move || theme.get().border_subtle)
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || ws_cancel_btn.close_prompt())
                        .child(
                            text_reactive(move || t("prompt.cancel"))
                                .font_size(12.5)
                                .font_weight(600)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text),
                        ),
                )
                .child(
                    row()
                        .focus_handle(confirm_focus)
                        .autofocus(true)
                        .h(32.0)
                        .px(16.0)
                        .rounded(7.0)
                        .align_center()
                        .justify_center()
                        .cursor(CursorShape::Pointer)
                        .role(Role::Button)
                        .aria_label("Confirm prompt")
                        .bind_bg(move || {
                            let t = theme.get();
                            if is_danger_kind(kind_sig.get().as_ref()) {
                                t.danger
                            } else {
                                t.accent
                            }
                        })
                        .bind_hover_bg(move || {
                            let t = theme.get();
                            if is_danger_kind(kind_sig.get().as_ref()) {
                                t.danger.mix_oklab(Color::WHITE, 0.10)
                            } else {
                                t.accent_hover
                            }
                        })
                        .bind_focus_ring(move || theme.get().focus_ring)
                        .on_click(move || {
                            let _ = ws_submit_btn.submit_prompt(&ctx_submit_btn);
                        })
                        .child(
                            text_reactive(move || match kind_sig.get() {
                                Some(FilePromptKind::Delete(_)) => t("prompt.delete"),
                                Some(FilePromptKind::ConfirmDiscardChanges { .. }) => {
                                    t("prompt.discard_yes")
                                }
                                _ => t("prompt.confirm"),
                            })
                            .font_size(12.5)
                            .font_weight(600)
                            .trim_text_box()
                            .bind_text_color(move || {
                                let t = theme.get();
                                if is_danger_kind(kind_sig.get().as_ref()) {
                                    t.danger_fg
                                } else {
                                    t.accent_fg
                                }
                            }),
                        ),
                ),
        )
}
