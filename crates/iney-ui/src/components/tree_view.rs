//! Collapsible virtualized desktop `tree_view` (IDE file explorer / Telegram folder tree)
//! with WAI-ARIA keyboard navigation and optional internal drag-and-drop reparenting.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;

use iney_core::{Role, View, col, row, text, virtual_list};
use iney_math::{Color, Edges, Point};
use iney_platform::{CursorShape, Key};
use iney_reactive::{Signal, batch, create_effect, create_memo, create_signal};
use iney_text::TextWrap;

use crate::icons::{Icon, icon_colored, icon_muted};
use crate::theme::Theme;

/// Hierarchical node displayed inside a [`tree_view`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    pub id: String,
    pub label: String,
    pub icon: Option<String>,
    pub vector_icon: Option<Icon>,
    pub badge: Option<String>,
    pub children: Vec<Self>,
}

impl TreeNode {
    pub fn leaf(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            vector_icon: None,
            badge: None,
            children: Vec::new(),
        }
    }

    pub fn branch(id: impl Into<String>, label: impl Into<String>, children: Vec<Self>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            vector_icon: None,
            badge: None,
            children,
        }
    }

    pub fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub const fn vector_icon(mut self, icon: Icon) -> Self {
        self.vector_icon = Some(icon);
        self
    }

    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }
}

/// Flattened visible row produced from the expanded [`TreeNode`] forest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatTreeRow {
    pub id: String,
    pub parent_id: Option<String>,
    pub label: String,
    pub icon: Option<String>,
    pub vector_icon: Option<Icon>,
    pub badge: Option<String>,
    pub depth: usize,
    pub has_children: bool,
    pub is_expanded: bool,
}

/// Reactive expansion & selection controller for [`tree_view`].
#[derive(Debug, Clone)]
pub struct TreeViewState {
    pub expanded: Signal<HashSet<String>>,
    pub selected: Signal<Option<String>>,
}

impl Default for TreeViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl TreeViewState {
    pub fn new() -> Self {
        Self {
            expanded: create_signal(HashSet::new()),
            selected: create_signal(None),
        }
    }

    pub fn with_expanded(ids: impl IntoIterator<Item = impl Into<String>>) -> Self {
        let set: HashSet<String> = ids.into_iter().map(Into::into).collect();
        Self {
            expanded: create_signal(set),
            selected: create_signal(None),
        }
    }

    pub fn toggle(&self, id: &str) {
        self.expanded.update(|set| {
            if !set.remove(id) {
                set.insert(id.to_owned());
            }
        });
    }

    pub fn set_expanded(&self, id: &str, open: bool) {
        self.expanded.update(|set| {
            if open {
                set.insert(id.to_owned());
            } else {
                set.remove(id);
            }
        });
    }

    pub fn expand_all(&self, roots: &[TreeNode]) {
        let mut all = HashSet::new();
        collect_branch_ids(roots, &mut all);
        self.expanded.set(all);
    }

    pub fn collapse_all(&self) {
        self.expanded.set(HashSet::new());
    }

    pub fn flatten(roots: &[TreeNode], expanded: &HashSet<String>) -> Vec<FlatTreeRow> {
        let mut out = Vec::new();
        flatten_rec(roots, None, 0, expanded, &mut out);
        out
    }
}

fn collect_branch_ids(nodes: &[TreeNode], out: &mut HashSet<String>) {
    for n in nodes {
        if !n.children.is_empty() {
            out.insert(n.id.clone());
            collect_branch_ids(&n.children, out);
        }
    }
}

fn flatten_rec(
    nodes: &[TreeNode],
    parent_id: Option<&str>,
    depth: usize,
    expanded: &HashSet<String>,
    out: &mut Vec<FlatTreeRow>,
) {
    for n in nodes {
        let has_children = !n.children.is_empty();
        let is_expanded = has_children && expanded.contains(&n.id);
        out.push(FlatTreeRow {
            id: n.id.clone(),
            parent_id: parent_id.map(str::to_owned),
            label: n.label.clone(),
            icon: n.icon.clone(),
            vector_icon: n.vector_icon,
            badge: n.badge.clone(),
            depth,
            has_children,
            is_expanded,
        });
        if is_expanded {
            flatten_rec(&n.children, Some(&n.id), depth + 1, expanded, out);
        }
    }
}

/// Optional drop handler `(dragged_node_id, target_node_id)` for tree reparenting.
pub type TreeDropHandler = Rc<dyn Fn(&str, &str)>;

/// Optional right-click context menu handler `(node_id, cursor_pos)` for tree rows.
pub type TreeContextHandler = Rc<dyn Fn(&str, Point)>;

/// Virtualized collapsible desktop tree view with WAI-ARIA arrow-key navigation
/// (`ArrowUp`/`Down`, `ArrowRight` expand/enter, `ArrowLeft` collapse/parent, `Enter`/`Space`)
/// and optional drag-and-drop between nodes.
pub fn tree_view(
    theme: Theme,
    roots: Signal<Vec<TreeNode>>,
    state: TreeViewState,
    on_select: impl Fn(&str) + 'static,
    on_drop_into: Option<TreeDropHandler>,
) -> View {
    build_tree_view(theme, roots, state, on_select, on_drop_into, None, true)
}

/// Borderless docked variant of [`tree_view`] designed for IDE sidebars and navigation rails
/// without nested card outlines.
pub fn tree_view_flat(
    theme: Theme,
    roots: Signal<Vec<TreeNode>>,
    state: TreeViewState,
    on_select: impl Fn(&str) + 'static,
    on_drop_into: Option<TreeDropHandler>,
) -> View {
    build_tree_view(theme, roots, state, on_select, on_drop_into, None, false)
}

/// Variant of [`tree_view`] with per-row right-click context menu callback.
pub fn tree_view_with_context(
    theme: Theme,
    roots: Signal<Vec<TreeNode>>,
    state: TreeViewState,
    on_select: impl Fn(&str) + 'static,
    on_drop_into: Option<TreeDropHandler>,
    on_context_menu: Option<TreeContextHandler>,
) -> View {
    build_tree_view(
        theme,
        roots,
        state,
        on_select,
        on_drop_into,
        on_context_menu,
        true,
    )
}

/// Borderless variant of [`tree_view_flat`] with per-row right-click context menu callback.
pub fn tree_view_flat_with_context(
    theme: Theme,
    roots: Signal<Vec<TreeNode>>,
    state: TreeViewState,
    on_select: impl Fn(&str) + 'static,
    on_drop_into: Option<TreeDropHandler>,
    on_context_menu: Option<TreeContextHandler>,
) -> View {
    build_tree_view(
        theme,
        roots,
        state,
        on_select,
        on_drop_into,
        on_context_menu,
        false,
    )
}

#[allow(clippy::too_many_lines)]
fn build_tree_view(
    theme: Theme,
    roots: Signal<Vec<TreeNode>>,
    state: TreeViewState,
    on_select: impl Fn(&str) + 'static,
    on_drop_into: Option<TreeDropHandler>,
    on_context_menu: Option<TreeContextHandler>,
    framed: bool,
) -> View {
    let flat_rows = create_signal(Arc::new(Vec::<FlatTreeRow>::new()));
    let flat_count = create_signal(0_usize);
    let has_any_branch_sig = create_signal(false);
    let version = create_signal(0_u64);
    let scroll_target = create_signal(None::<usize>);

    // Borrow both `roots` and `expanded` in place (zero deep clone of collapsed subtrees)
    // and perform a single flatten on mount rather than duplicating work.
    let exp_sig = state.expanded;
    let first_run = Cell::new(true);
    create_effect(move || {
        let next = roots.with(|r| exp_sig.with(|exp| TreeViewState::flatten(r, exp)));
        let len = next.len();
        let any_branch = next.iter().any(|r| r.has_children);
        let is_init = first_run.replace(false);
        batch(|| {
            flat_rows.set(Arc::new(next));
            flat_count.set(len);
            has_any_branch_sig.set(any_branch);
            if !is_init {
                version.update(|v| *v = v.wrapping_add(1));
            }
        });
    });
    let initial_len = flat_count.get_untracked();

    let on_sel_rc: Rc<dyn Fn(&str)> = Rc::new(on_select);
    let st_item = state.clone();
    let sel_item_cb = Rc::clone(&on_sel_rc);

    let list = virtual_list(initial_len, 32.0, false, move |idx| {
        let rows = flat_rows.get_untracked();
        let Some(entry) = rows.get(idx).cloned() else {
            return row().w_full().h(32.0);
        };
        let row_id: Rc<str> = Rc::from(entry.id.as_str());
        let row_id_memo = Rc::clone(&row_id);
        let row_id_click = Rc::clone(&row_id);
        let label = entry.label.clone();
        let has_children = entry.has_children;
        let is_expanded = entry.is_expanded;

        let st_click = st_item.clone();
        let sel_cb = Rc::clone(&sel_item_cb);
        let sel_sig = st_item.selected;
        let is_selected =
            create_memo(move || sel_sig.with(|cur| cur.as_deref() == Some(row_id_memo.as_ref())));

        let has_any_branch = has_any_branch_sig.get_untracked();

        // Purely visual expansion chevron — clicking anywhere on a folder row expands/collapses it.
        // Depth indentation is applied as left margin directly on the leading slot so it never
        // introduces an extra flex gap, keeping left and right row padding visually symmetric.
        let depth_indent = (entry.depth as f32) * 10.0;
        let active_bar = row().w(2.0).h(15.0).rounded(1.0).bind_bg(move || {
            let t = theme.get();
            if is_selected.get() {
                t.accent
            } else {
                Color::TRANSPARENT
            }
        });

        let mut item = row()
            .w_full()
            .h(32.0)
            .padding(Edges::new(0.0, 8.0, 0.0, 4.0))
            .gap(4.0)
            .align_center()
            .rounded(6.0)
            .cursor(CursorShape::Pointer)
            .role(Role::TreeItem)
            .clip()
            .bind_bg(move || {
                let t = theme.get();
                if is_selected.get() {
                    t.accent
                        .with_alpha(if t.scheme == iney_platform::ColorScheme::Dark {
                            0.14
                        } else {
                            0.11
                        })
                } else {
                    Color::TRANSPARENT
                }
            })
            .bind_hover_bg(move || theme.get().surface_hover)
            .on_click(move || {
                st_click.selected.set(Some((*row_id_click).to_owned()));
                if has_children {
                    st_click.toggle(&row_id_click);
                }
                sel_cb(&row_id_click);
            })
            .focusable(false)
            .child(active_bar);

        if let Some(ref ctx_cb) = on_context_menu {
            let st_rc = st_item.clone();
            let id_rc = Rc::clone(&row_id);
            let cb = Rc::clone(ctx_cb);
            item = item.on_right_click(move |pos| {
                st_rc.selected.set(Some((*id_rc).to_owned()));
                cb(&id_rc, pos);
            });
        }

        if has_children {
            let chev_kind = if is_expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let mut chev = row()
                .w(12.0)
                .h(16.0)
                .align_center()
                .justify_center()
                .child(icon_muted(theme, chev_kind, 11.5));
            if depth_indent > 0.5 {
                chev = chev.margin(Edges::new(0.0, 0.0, 0.0, depth_indent));
            }
            item = item.child(chev);
        } else if has_any_branch {
            let mut spacer = row().w(12.0).h(16.0);
            if depth_indent > 0.5 {
                spacer = spacer.margin(Edges::new(0.0, 0.0, 0.0, depth_indent));
            }
            item = item.child(spacer);
        }

        if let Some(vico) = entry.vector_icon {
            let resolved_icon = match (vico, has_children, is_expanded) {
                (Icon::Folder, true, true) => Icon::FolderOpen,
                _ => vico,
            };
            item = item.child(icon_colored(resolved_icon, 15.5, move || {
                let t = theme.get();
                if is_selected.get() {
                    t.accent
                } else if has_children {
                    t.text_muted
                } else {
                    t.accent.mix_oklab(t.text_muted, 0.35)
                }
            }));
        } else if let Some(icon) = entry.icon {
            item = item.child(
                text(icon)
                    .font_size(14.0)
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().accent),
            );
        }

        // Clipped full-height label wrapper keeps descenders intact while guaranteeing truncated
        // labels (`…`) can never bleed into the trailing file-type badge.
        item = item.child(
            row()
                .flex_grow(1.0)
                .min_w(0.0)
                .h_full()
                .align_center()
                .clip()
                .child(
                    text(label.clone())
                        .flex_grow(1.0)
                        .min_w(0.0)
                        .font_size(13.5)
                        .font_weight(if has_children { 580 } else { 460 })
                        .text_wrap(TextWrap::Ellipsis)
                        .trim_text_box()
                        .bind_text_color(move || {
                            let t = theme.get();
                            if has_children || is_selected.get() {
                                t.text
                            } else {
                                t.text.mix_oklab(t.text_muted, 0.16)
                            }
                        }),
                ),
        );

        if let Some(badge_txt) = entry.badge {
            item = item.child(
                text(badge_txt)
                    .font_size(10.5)
                    .font_family("monospace")
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text_color(move || theme.get().text_muted.with_alpha(0.68)),
            );
        }

        if let Some(drop_cb) = &on_drop_into {
            let drag_id = (*row_id).to_owned();
            let target_id = row_id;
            let cb = Rc::clone(drop_cb);
            item = item
                .draggable("tree/node", drag_id, label)
                .bind_drop_bg(move || theme.get().accent.with_alpha(0.24))
                .drop_target("tree/node", move |payload, _, _| {
                    if payload.data != target_id.as_ref() {
                        cb(&payload.data, &target_id);
                    }
                });
        }

        item
    })
    .w_full()
    .flex_grow(1.0)
    .gap(1.0)
    .bind_virtual_count(flat_count.read_only())
    .bind_virtual_refresh(version)
    .bind_virtual_scroll_to(scroll_target);

    let st_key = state;
    let cb_key = on_sel_rc;
    let mut container = col()
        .w_full()
        .h_full()
        .padding(if framed {
            Edges::all(6.0)
        } else {
            Edges::new(4.0, 6.0, 6.0, 6.0)
        })
        .role(Role::Tree)
        .aria_label("Tree view")
        .focusable(true)
        .bind_bg(move || theme.get().surface)
        .clip();
    if framed {
        container = container
            .rounded(theme.get_untracked().radius_md)
            .bind_border(1.0, move || theme.get().border_subtle);
    }
    container
        .on_key(move |key, mods| {
            if mods.ctrl || mods.alt || mods.super_key {
                return false;
            }
            let rows = flat_rows.get_untracked();
            if rows.is_empty() {
                return false;
            }
            let cur_idx = st_key
                .selected
                .get_untracked()
                .and_then(|sel| rows.iter().position(|r| r.id == sel))
                .unwrap_or(0);
            let cur = &rows[cur_idx];
            match key {
                Key::ArrowDown => {
                    let next_idx = (cur_idx + 1).min(rows.len() - 1);
                    let next = &rows[next_idx];
                    st_key.selected.set(Some(next.id.clone()));
                    scroll_target.set(Some(next_idx));
                    true
                }
                Key::ArrowUp => {
                    let prev_idx = cur_idx.saturating_sub(1);
                    let prev = &rows[prev_idx];
                    st_key.selected.set(Some(prev.id.clone()));
                    scroll_target.set(Some(prev_idx));
                    true
                }
                Key::PageDown => {
                    let next_idx = (cur_idx + 10).min(rows.len() - 1);
                    let next = &rows[next_idx];
                    st_key.selected.set(Some(next.id.clone()));
                    scroll_target.set(Some(next_idx));
                    true
                }
                Key::PageUp => {
                    let prev_idx = cur_idx.saturating_sub(10);
                    let prev = &rows[prev_idx];
                    st_key.selected.set(Some(prev.id.clone()));
                    scroll_target.set(Some(prev_idx));
                    true
                }
                Key::ArrowRight => {
                    if cur.has_children && !cur.is_expanded {
                        st_key.set_expanded(&cur.id, true);
                    } else if cur.has_children && cur_idx + 1 < rows.len() {
                        let child_idx = cur_idx + 1;
                        let child = &rows[child_idx];
                        st_key.selected.set(Some(child.id.clone()));
                        scroll_target.set(Some(child_idx));
                    }
                    true
                }
                Key::ArrowLeft => {
                    if cur.has_children && cur.is_expanded {
                        st_key.set_expanded(&cur.id, false);
                    } else if let Some(pid) = &cur.parent_id {
                        let parent_idx = rows.iter().position(|r| r.id == *pid);
                        st_key.selected.set(Some(pid.clone()));
                        if let Some(pidx) = parent_idx {
                            scroll_target.set(Some(pidx));
                        }
                    }
                    true
                }
                Key::Enter => {
                    if cur.has_children {
                        st_key.toggle(&cur.id);
                    } else {
                        cb_key(&cur.id);
                    }
                    true
                }
                Key::Space => {
                    if cur.has_children {
                        st_key.toggle(&cur.id);
                    }
                    true
                }
                Key::Home => {
                    let first = &rows[0];
                    st_key.selected.set(Some(first.id.clone()));
                    scroll_target.set(Some(0));
                    true
                }
                Key::End => {
                    let tail_idx = rows.len() - 1;
                    let tail = &rows[tail_idx];
                    st_key.selected.set(Some(tail.id.clone()));
                    scroll_target.set(Some(tail_idx));
                    true
                }
                _ => false,
            }
        })
        .child(list)
}
