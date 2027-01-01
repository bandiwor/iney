//! Top-layer `Ctrl+K` command palette (static and dynamic variants) with live filtering,
//! keyboard navigation, auto-focusing search input, and light-dismiss.

use std::cell::Cell;
use std::rc::Rc;

use iney_core::{
    FocusHandle, Role, SpringConfig, View, col, modal_dialog, row, scoped_view, text, text_input,
    text_reactive, use_entry_spring,
};
use iney_math::{Color, Transform2D};
use iney_platform::{CursorShape, Key};
use iney_reactive::{Signal, create_effect, create_memo, create_signal};
use iney_text::TextWrap;

use super::display::{divider, kbd};
use crate::icons::{Icon, icon_muted};
use crate::theme::Theme;

/// Action entry displayed inside a [`command_palette`] or [`command_palette_dynamic`].
#[derive(Clone)]
pub struct CommandItem {
    pub title: String,
    pub category: String,
    pub shortcut: Option<String>,
    pub on_run: Rc<dyn Fn()>,
}

impl CommandItem {
    #[must_use]
    pub fn new(
        title: impl Into<String>,
        category: impl Into<String>,
        shortcut: Option<&str>,
        on_run: impl Fn() + 'static,
    ) -> Self {
        Self {
            title: title.into(),
            category: category.into(),
            shortcut: shortcut.map(str::to_owned),
            on_run: Rc::new(on_run),
        }
    }
}

impl std::fmt::Debug for CommandItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandItem")
            .field("title", &self.title)
            .field("category", &self.category)
            .field("shortcut", &self.shortcut)
            .finish_non_exhaustive()
    }
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle_lower_ascii: &[u8]) -> bool {
    let hb = haystack.as_bytes();
    let nlen = needle_lower_ascii.len();
    if nlen == 0 {
        return true;
    }
    if nlen > hb.len() {
        return false;
    }
    let first = needle_lower_ascii[0];
    let limit = hb.len() - nlen;
    let mut i = 0;
    while i <= limit {
        if hb[i].to_ascii_lowercase() == first {
            let mut j = 1;
            while j < nlen && hb[i + j].to_ascii_lowercase() == needle_lower_ascii[j] {
                j += 1;
            }
            if j == nlen {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn filter_command_indices(commands: &[CommandItem], raw_query: &str) -> Vec<usize> {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() {
        return (0..commands.len()).collect();
    }
    if trimmed.is_ascii() {
        let q = trimmed.to_ascii_lowercase();
        let qb = q.as_bytes();
        return commands
            .iter()
            .enumerate()
            .filter_map(|(idx, c)| {
                (contains_ascii_ci(&c.title, qb) || contains_ascii_ci(&c.category, qb))
                    .then_some(idx)
            })
            .collect();
    }
    let q = trimmed.to_lowercase();
    commands
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| {
            (c.title.to_lowercase().contains(&q) || c.category.to_lowercase().contains(&q))
                .then_some(idx)
        })
        .collect()
}

/// Top-layer `Ctrl+K`-style command palette with spring entry motion, live filtering,
/// keyboard `ArrowUp`/`ArrowDown`/`Enter` execution, auto-focusing search input,
/// shortcut keycaps, and automatic light-dismiss (`Escape` or backdrop click).
pub fn command_palette(theme: Theme, open: Signal<bool>, commands: Vec<CommandItem>) -> View {
    let cmds = create_signal(commands);
    command_palette_dynamic(theme, open, cmds)
}

/// Localized UI strings for [`command_palette_dynamic_localized`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandPaletteLabels {
    pub title: String,
    pub placeholder: String,
    pub empty: String,
}

impl Default for CommandPaletteLabels {
    fn default() -> Self {
        Self {
            title: String::from("Command Palette"),
            placeholder: String::from("Type a command, file, or category..."),
            empty: String::from("No matching commands"),
        }
    }
}

/// Dynamic reactive variant of [`command_palette`] whose command list can update live as open
/// files, buffers, or workspace actions change.
pub fn command_palette_dynamic(
    theme: Theme,
    open: Signal<bool>,
    commands: Signal<Vec<CommandItem>>,
) -> View {
    command_palette_dynamic_localized(theme, open, commands, None)
}

/// Localized dynamic command palette whose heading, placeholder, and empty-state copy react to
/// `labels` (e.g. live i18n locale switching).
pub fn command_palette_dynamic_localized(
    theme: Theme,
    open: Signal<bool>,
    commands: Signal<Vec<CommandItem>>,
    labels: Option<Signal<CommandPaletteLabels>>,
) -> View {
    command_palette_impl(theme, open, commands, labels, None, None)
}

/// Localized dynamic command palette with an externally controllable `query` signal (e.g.
/// prefilling `":"` for Vim Ex command mode) and a custom query submit handler invoked on `Enter`
/// before falling back to the selected [`CommandItem`].
pub fn command_palette_with_query(
    theme: Theme,
    open: Signal<bool>,
    commands: Signal<Vec<CommandItem>>,
    labels: Option<Signal<CommandPaletteLabels>>,
    external_query: Signal<String>,
    on_submit_query: impl Fn(&str) -> bool + 'static,
) -> View {
    command_palette_impl(
        theme,
        open,
        commands,
        labels,
        Some(external_query),
        Some(Rc::new(on_submit_query)),
    )
}

type QuerySubmitHandler = Rc<dyn Fn(&str) -> bool>;

fn command_palette_impl(
    theme: Theme,
    open: Signal<bool>,
    commands: Signal<Vec<CommandItem>>,
    labels: Option<Signal<CommandPaletteLabels>>,
    external_query: Option<Signal<String>>,
    on_submit_query: Option<QuerySubmitHandler>,
) -> View {
    scoped_view(move |_| {
        let query = external_query.unwrap_or_else(|| create_signal(String::new()));
        let selected = create_signal(0_usize);
        let scroll_target: Signal<Option<usize>> = create_signal(None);
        let search_focus = FocusHandle::new();
        let mounted = Rc::new(Cell::new(false));
        let mounted_cap = Rc::clone(&mounted);

        let filtered = create_memo(move || {
            if !open.get() {
                return Rc::new(Vec::new());
            }
            query.with(|q| commands.with(|cmds| Rc::new(filter_command_indices(cmds, q))))
        });

        create_effect(move || {
            if open.get() {
                selected.set(0);
                scroll_target.set(Some(0));
            } else {
                query.set(String::new());
                selected.set(0);
                scroll_target.set(Some(0));
            }
        });
        create_effect(move || {
            let _ = query.get();
            selected.set(0);
            scroll_target.set(Some(0));
        });
        create_effect(move || {
            let count = filtered.with(|m| m.len());
            let max_idx = count.saturating_sub(1);
            if selected.get_untracked() > max_idx {
                selected.set(max_idx);
            }
        });
        create_effect(move || {
            let idx = selected.get();
            if open.get() {
                scroll_target.set(Some(idx));
            }
        });

        let entry = use_entry_spring(
            SpringConfig::POPOVER,
            move || open.get(),
            move || theme.get().reduced_motion,
        );

        let list = col()
            .w_full()
            .max_h(340.0)
            .overflow(iney_core::Overflow::ScrollY)
            .gap(4.0)
            .bind_scroll_child_into_view(scroll_target)
            .bind_children(
                move || {
                    if !open.get() {
                        return None;
                    }
                    Some(filtered.get())
                },
                move |state| {
                    let Some(matches) = state else {
                        return Vec::new();
                    };
                    if matches.is_empty() {
                        return vec![
                            row().w_full().py(14.0).justify_center().child(
                                text_reactive(move || {
                                    labels.map_or_else(
                                        || String::from("No matching commands"),
                                        |l| l.with(|v| v.empty.clone()),
                                    )
                                })
                                .font_size(13.0)
                                .bind_text_color(move || theme.get().text_muted),
                            ),
                        ];
                    }
                    commands.with_untracked(|cmds| {
                        matches
                            .iter()
                            .copied()
                            .enumerate()
                            .filter_map(|(vis_idx, cmd_idx)| {
                                let item = cmds.get(cmd_idx)?;
                                let on_run = Rc::clone(&item.on_run);
                                let mut row_view = row()
                                    .w_full()
                                    .px(11.0)
                                    .py(8.0)
                                    .gap(12.0)
                                    .rounded(9.0)
                                    .align_center()
                                    .justify_between()
                                    .cursor(CursorShape::Pointer)
                                    .role(Role::MenuItem)
                                    .aria_label(item.title.clone())
                                    .bind_bg(move || {
                                        let t = theme.get();
                                        if selected.get() == vis_idx {
                                            t.accent.with_alpha(0.18)
                                        } else {
                                            Color::TRANSPARENT
                                        }
                                    })
                                    .bind_hover_bg(move || theme.get().surface_hover)
                                    .bind_active_bg(move || theme.get().surface_active)
                                    .bind_focus_ring(move || theme.get().focus_ring)
                                    .on_click(move || {
                                        open.set(false);
                                        on_run();
                                    })
                                    .child(
                                        row()
                                            .gap(8.0)
                                            .align_center()
                                            .child(
                                                text(item.title.clone())
                                                    .font_size(13.5)
                                                    .font_weight(600)
                                                    .bind_text_color(move || theme.get().text),
                                            )
                                            .child(
                                                text(item.category.clone())
                                                    .font_size(11.5)
                                                    .bind_text_color(move || {
                                                        theme.get().text_muted
                                                    }),
                                            ),
                                    );
                                if let Some(ref sc) = item.shortcut {
                                    row_view = row_view.child(kbd(theme, sc.clone()));
                                }
                                Some(row_view)
                            })
                            .collect()
                    })
                },
            );

        let initial_placeholder = labels.map_or_else(
            || String::from("Type a command, file, or category..."),
            |l| l.with_untracked(|v| v.placeholder.clone()),
        );
        let search_bar = row()
            .w_full()
            .px(11.0)
            .py(8.0)
            .gap(9.0)
            .rounded(8.0)
            .align_center()
            .bind_bg(move || theme.get().surface)
            .bind_border(1.0, move || theme.get().border_subtle)
            .child(icon_muted(theme, Icon::Search, 15.0))
            .child(
                text_input(initial_placeholder)
                    .focus_handle(search_focus)
                    .flex_grow(1.0)
                    .font_size(13.5)
                    .aria_label("Command palette search")
                    .bind_text(move || query.get())
                    .bind_text_color(move || theme.get().text)
                    .bind_focus_ring(move || theme.get().focus_ring)
                    .on_text_change(move |txt| query.set(txt.to_owned()))
                    .on_key(move |key, _| match key {
                        Key::ArrowDown => {
                            let count = filtered.with_untracked(|m| m.len());
                            if count > 0 {
                                selected.update(|s| {
                                    let cur = (*s).min(count - 1);
                                    *s = (cur + 1) % count;
                                });
                            }
                            true
                        }
                        Key::ArrowUp => {
                            let count = filtered.with_untracked(|m| m.len());
                            if count > 0 {
                                selected.update(|s| {
                                    let cur = (*s).min(count - 1);
                                    *s = (cur + count - 1) % count;
                                });
                            }
                            true
                        }
                        _ => false,
                    })
                    .on_submit(move |_| {
                        let q = query.get_untracked();
                        // Vim Ex command-line priority: any `:`-prefixed input executes directly
                        // (e.g. `:w`, `:wa`, `:wq`, `:q`, `:qa`, `:42`, `:e path.rs`).
                        if let Some(ref submit_fn) = on_submit_query
                            && q.trim_start().starts_with(':')
                            && submit_fn(&q)
                        {
                            open.set(false);
                            return;
                        }
                        let runner = filtered.with_untracked(|matches| {
                            let idx = selected
                                .get_untracked()
                                .min(matches.len().saturating_sub(1));
                            let cmd_idx = *matches.get(idx)?;
                            commands.with_untracked(|cmds| {
                                cmds.get(cmd_idx).map(|c| Rc::clone(&c.on_run))
                            })
                        });
                        if let Some(cb) = runner {
                            open.set(false);
                            cb();
                        } else if let Some(ref submit_fn) = on_submit_query
                            && submit_fn(&q)
                        {
                            open.set(false);
                        }
                    }),
            );

        modal_dialog(true, theme.get_untracked().scrim)
            .capture_id(move |_| mounted_cap.set(true))
            .visible_when(move || {
                let is_open = open.get();
                if mounted.get() && is_open {
                    search_focus.focus();
                }
                is_open
            })
            .bind_modal_scrim(move || {
                let scrim = theme.get().scrim;
                let p = entry.get().clamp(0.0, 1.0);
                scrim.with_alpha(scrim.a * (0.65 + 0.35 * p))
            })
            .bind_opacity(move || 0.82 + 0.18 * entry.get().clamp(0.0, 1.0))
            .bind_transform(move || {
                if theme.get().reduced_motion {
                    Transform2D::IDENTITY
                } else {
                    let p = entry.get().clamp(0.0, 1.0);
                    Transform2D::translate(0.0, (1.0 - p) * -6.0)
                }
            })
            .on_dismiss(move || open.set(false))
            .w(520.0)
            .max_w(580.0)
            .p(14.0)
            .gap(10.0)
            .rounded(12.0)
            .shadow(30.0, 12.0, Color::BLACK.with_alpha(0.45))
            .bind_bg(move || theme.get().surface_elevated)
            .bind_border(1.0, move || theme.get().border_subtle)
            .child(
                row()
                    .w_full()
                    .align_center()
                    .justify_between()
                    .child(
                        text_reactive(move || {
                            labels
                                .map_or_else(|| String::from("Command Palette"), |l| l.get().title)
                        })
                        .font_size(15.0)
                        .font_weight(700)
                        .text_wrap(TextWrap::Balance)
                        .bind_text_color(move || theme.get().text),
                    )
                    .child(
                        row()
                            .gap(6.0)
                            .align_center()
                            .child(kbd(theme, "↑↓"))
                            .child(kbd(theme, "Enter"))
                            .child(kbd(theme, "Esc")),
                    ),
            )
            .child(search_bar)
            .child(divider(theme, None))
            .child(list)
    })
}
