//! Virtualized desktop data table (`data_table`) supporting 100k+ rows in `O(visible)` memory,
//! sortable column headers, smooth live column resizing, and keyboard row navigation.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::rc::Rc;
use std::sync::Arc;

use iney_core::{Justify, Length, Role, View, col, row, text, virtual_list};
use iney_math::{Color, Edges};
use iney_platform::{CursorShape, Key};
use iney_reactive::{Signal, batch, create_signal, on_cleanup};
use iney_runtime::{CancelHandle, spawn_blocking, spawn_local};
use iney_text::{TextAlign, TextWrap};

use crate::theme::Theme;

/// Row count threshold above which [`DataTableState::toggle_sort_async`] offloads sorting to the
/// background blocking pool so UI frame budgets stay under 8–16 ms.
const ASYNC_SORT_THRESHOLD: usize = 4_096;

/// Sort direction on a table column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ColumnSort {
    #[default]
    None,
    Asc,
    Desc,
}

impl ColumnSort {
    pub const fn cycle(self) -> Self {
        match self {
            Self::None => Self::Asc,
            Self::Asc => Self::Desc,
            Self::Desc => Self::None,
        }
    }

    pub const fn glyph(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Asc => " ▲",
            Self::Desc => " ▼",
        }
    }
}

type CellTextFn<T> = Arc<dyn Fn(&T) -> String + Send + Sync>;
type SortCmpFn<T> = Arc<dyn Fn(&T, &T) -> Ordering + Send + Sync>;
type CellTextRef<'a, T> = &'a (dyn Fn(&T) -> String + Send + Sync);
type SortCmpRef<'a, T> = &'a (dyn Fn(&T, &T) -> Ordering + Send + Sync);

/// Schema definition for one column of a [`data_table`].
pub struct TableColumn<T> {
    pub id: &'static str,
    pub header: String,
    pub initial_width: f32,
    pub min_width: f32,
    pub max_width: f32,
    pub sortable: bool,
    pub resizable: bool,
    pub align: TextAlign,
    pub cell_text: CellTextFn<T>,
    pub sort_cmp: Option<SortCmpFn<T>>,
}

impl<T> Clone for TableColumn<T> {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            header: self.header.clone(),
            initial_width: self.initial_width,
            min_width: self.min_width,
            max_width: self.max_width,
            sortable: self.sortable,
            resizable: self.resizable,
            align: self.align,
            cell_text: Arc::clone(&self.cell_text),
            sort_cmp: self.sort_cmp.as_ref().map(Arc::clone),
        }
    }
}

impl<T> std::fmt::Debug for TableColumn<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TableColumn")
            .field("id", &self.id)
            .field("header", &self.header)
            .field("initial_width", &self.initial_width)
            .field("sortable", &self.sortable)
            .field("resizable", &self.resizable)
            .finish_non_exhaustive()
    }
}

impl<T> TableColumn<T> {
    pub fn new(
        id: &'static str,
        header: impl Into<String>,
        initial_width: f32,
        cell_text: impl Fn(&T) -> String + Send + Sync + 'static,
    ) -> Self {
        Self {
            id,
            header: header.into(),
            initial_width,
            min_width: 64.0,
            max_width: 560.0,
            sortable: true,
            resizable: true,
            align: TextAlign::Start,
            cell_text: Arc::new(cell_text),
            sort_cmp: None,
        }
    }

    pub fn min_max(mut self, min_w: f32, max_w: f32) -> Self {
        self.min_width = min_w;
        self.max_width = max_w;
        self
    }

    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    pub fn sortable(mut self, yes: bool) -> Self {
        self.sortable = yes;
        self
    }

    pub fn resizable(mut self, yes: bool) -> Self {
        self.resizable = yes;
        self
    }

    pub fn sort_by(mut self, cmp: impl Fn(&T, &T) -> Ordering + Send + Sync + 'static) -> Self {
        self.sortable = true;
        self.sort_cmp = Some(Arc::new(cmp));
        self
    }

    /// Convenience typed key comparator (zero per-row `String` allocations during sorting).
    pub fn sort_by_key<K: Ord>(mut self, key_fn: impl Fn(&T) -> K + Send + Sync + 'static) -> Self {
        self.sortable = true;
        self.sort_cmp = Some(Arc::new(move |a, b| key_fn(a).cmp(&key_fn(b))));
        self
    }
}

/// Reactive state controller for a virtualized [`data_table`].
pub struct DataTableState<T: 'static> {
    pub rows: Signal<Arc<Vec<T>>>,
    pub sorted_indices: Signal<Arc<Vec<usize>>>,
    pub row_count: Signal<usize>,
    pub sort: Signal<Option<(usize, ColumnSort)>>,
    pub col_widths: Vec<Signal<f32>>,
    pub selected_visual_row: Signal<Option<usize>>,
    pub version: Signal<u64>,
    pub is_sorting: Signal<bool>,
    sort_gen: Rc<Cell<u64>>,
    active_sort: Rc<RefCell<Option<CancelHandle>>>,
}

impl<T: 'static> Clone for DataTableState<T> {
    fn clone(&self) -> Self {
        Self {
            rows: self.rows,
            sorted_indices: self.sorted_indices,
            row_count: self.row_count,
            sort: self.sort,
            col_widths: self.col_widths.clone(),
            selected_visual_row: self.selected_visual_row,
            version: self.version,
            is_sorting: self.is_sorting,
            sort_gen: Rc::clone(&self.sort_gen),
            active_sort: Rc::clone(&self.active_sort),
        }
    }
}

impl<T: 'static> std::fmt::Debug for DataTableState<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DataTableState")
            .field("rows", &self.row_count.get_untracked())
            .field("sort", &self.sort.get_untracked())
            .finish_non_exhaustive()
    }
}

impl<T: 'static> DataTableState<T> {
    pub fn new(rows: Vec<T>, columns: &[TableColumn<T>]) -> Self {
        let len = rows.len();
        let indices: Vec<usize> = (0..len).collect();
        let col_widths = columns
            .iter()
            .map(|c| create_signal(c.initial_width.clamp(c.min_width, c.max_width)))
            .collect();
        let active_sort: Rc<RefCell<Option<CancelHandle>>> = Rc::new(RefCell::new(None));
        {
            let cancel_ref = Rc::clone(&active_sort);
            on_cleanup(move || {
                if let Some(prev) = cancel_ref.borrow_mut().take() {
                    prev.cancel();
                }
            });
        }
        Self {
            rows: create_signal(Arc::new(rows)),
            sorted_indices: create_signal(Arc::new(indices)),
            row_count: create_signal(len),
            sort: create_signal(None),
            col_widths,
            selected_visual_row: create_signal(None),
            version: create_signal(0_u64),
            is_sorting: create_signal(false),
            sort_gen: Rc::new(Cell::new(0)),
            active_sort,
        }
    }

    fn cancel_pending_sort(&self) -> u64 {
        if let Some(prev) = self.active_sort.borrow_mut().take() {
            prev.cancel();
        }
        let next = self.sort_gen.get().wrapping_add(1);
        self.sort_gen.set(next);
        next
    }

    pub fn set_rows(&self, rows: Vec<T>, columns: &[TableColumn<T>]) {
        self.cancel_pending_sort();
        batch(|| {
            let len = rows.len();
            self.rows.set(Arc::new(rows));
            self.row_count.set(len);
            self.selected_visual_row.set(None);
            self.is_sorting.set(false);
            self.recompute_order(columns);
        });
    }

    pub fn toggle_sort(&self, col_idx: usize, columns: &[TableColumn<T>]) {
        let Some(col) = columns.get(col_idx) else {
            return;
        };
        if !col.sortable {
            return;
        }
        self.cancel_pending_sort();
        let next = match self.sort.get_untracked() {
            Some((c, dir)) if c == col_idx => match dir.cycle() {
                ColumnSort::None => None,
                other => Some((col_idx, other)),
            },
            _ => Some((col_idx, ColumnSort::Asc)),
        };
        batch(|| {
            self.sort.set(next);
            self.is_sorting.set(false);
            self.recompute_order(columns);
        });
    }

    /// Toggles sorting on `col_idx`, offloading large datasets (`>= 4,096` rows) onto the
    /// background blocking pool by `Arc<Vec<T>>` snapshot while cancelling stale sorts.
    pub fn toggle_sort_async(&self, col_idx: usize, columns: &[TableColumn<T>])
    where
        T: Send + Sync + 'static,
    {
        let Some(col) = columns.get(col_idx) else {
            return;
        };
        if !col.sortable {
            return;
        }
        let rows = self.rows.get_untracked();
        if rows.len() < ASYNC_SORT_THRESHOLD {
            self.toggle_sort(col_idx, columns);
            return;
        }
        let gen_id = self.cancel_pending_sort();
        let next = match self.sort.get_untracked() {
            Some((c, dir)) if c == col_idx => match dir.cycle() {
                ColumnSort::None => None,
                other => Some((col_idx, other)),
            },
            _ => Some((col_idx, ColumnSort::Asc)),
        };
        self.sort.set(next);

        let Some((_, dir)) = next else {
            self.is_sorting.set(false);
            self.apply_sorted_indices((0..rows.len()).collect());
            return;
        };

        let cmp_opt = col.sort_cmp.as_ref().map(Arc::clone);
        let cell_fn = Arc::clone(&col.cell_text);
        self.is_sorting.set(true);

        let st = self.clone();
        let handle = spawn_local(async move {
            let sorted = spawn_blocking(move || {
                compute_sorted_indices(&rows, dir, cmp_opt.as_deref(), &*cell_fn)
            })
            .await;
            if st.sort_gen.get() != gen_id {
                return;
            }
            let _ = st.active_sort.borrow_mut().take();
            if let Ok(indices) = sorted {
                st.apply_sorted_indices(indices);
            }
            st.is_sorting.set(false);
        });
        *self.active_sort.borrow_mut() = Some(handle.cancel_handle());
    }

    fn apply_sorted_indices(&self, indices: Vec<usize>) {
        let prev_selected_raw = self
            .selected_visual_row
            .get_untracked()
            .and_then(|v| self.raw_index_at(v));
        let next_selected_visual =
            prev_selected_raw.and_then(|raw| indices.iter().position(|&idx| idx == raw));
        batch(|| {
            self.sorted_indices.set(Arc::new(indices));
            self.version.update(|v| *v = v.wrapping_add(1));
            if prev_selected_raw.is_some() {
                self.selected_visual_row.set(next_selected_visual);
            }
        });
    }

    fn recompute_order(&self, columns: &[TableColumn<T>]) {
        let rows = self.rows.get_untracked();
        let indices = if let Some((col_idx, dir)) = self.sort.get_untracked()
            && dir != ColumnSort::None
            && let Some(col) = columns.get(col_idx)
        {
            compute_sorted_indices(&rows, dir, col.sort_cmp.as_deref(), &*col.cell_text)
        } else {
            (0..rows.len()).collect()
        };
        self.apply_sorted_indices(indices);
    }

    pub fn column_width(&self, col_idx: usize) -> Option<Signal<f32>> {
        self.col_widths.get(col_idx).copied()
    }

    pub fn raw_index_at(&self, visual_row: usize) -> Option<usize> {
        self.sorted_indices.get_untracked().get(visual_row).copied()
    }
}

fn compute_sorted_indices<T>(
    rows: &[T],
    dir: ColumnSort,
    cmp: Option<SortCmpRef<'_, T>>,
    cell_fn: CellTextRef<'_, T>,
) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..rows.len()).collect();
    if dir == ColumnSort::None {
        return indices;
    }
    if let Some(cmp_fn) = cmp {
        indices.sort_unstable_by(|&a, &b| {
            let ord = cmp_fn(&rows[a], &rows[b]);
            let directed = if dir == ColumnSort::Desc {
                ord.reverse()
            } else {
                ord
            };
            directed.then_with(|| a.cmp(&b))
        });
    } else {
        // Precompute fallback string keys once (`O(N)` instead of `O(N log N)` allocations).
        let keys: Vec<String> = rows.iter().map(cell_fn).collect();
        indices.sort_unstable_by(|&a, &b| {
            let ord = keys[a].cmp(&keys[b]);
            let directed = if dir == ColumnSort::Desc {
                ord.reverse()
            } else {
                ord
            };
            directed.then_with(|| a.cmp(&b))
        });
    }
    indices
}

/// Renders a sticky-header, sortable, column-resizable, virtualized desktop [`data_table`].
///
/// Only visible rows are mounted in the scene graph (`O(visible)` memory & layout even for 100k+
/// rows), and dragging a column header divider resizes the header and all materialized cells live.
pub fn data_table<T: 'static>(
    theme: Theme,
    state: DataTableState<T>,
    columns: Vec<TableColumn<T>>,
    row_height: f32,
    on_row_select: impl Fn(usize) + 'static,
) -> View {
    let trigger: SortTriggerFn<T> =
        Rc::new(|col_idx, st: &DataTableState<T>, cols: &[TableColumn<T>]| {
            st.toggle_sort(col_idx, cols);
        });
    data_table_inner(theme, state, columns, row_height, on_row_select, &trigger)
}

/// Asynchronous-sorting variant of [`data_table`] for `Send + Sync` row data.
///
/// Sorts `< 4,096` rows immediately on click and offloads larger tables onto the background
/// blocking pool (`DataTableState::toggle_sort_async`) so sorting 100k+ rows never stalls a frame.
pub fn data_table_async<T: Send + Sync + 'static>(
    theme: Theme,
    state: DataTableState<T>,
    columns: Vec<TableColumn<T>>,
    row_height: f32,
    on_row_select: impl Fn(usize) + 'static,
) -> View {
    let trigger: SortTriggerFn<T> =
        Rc::new(|col_idx, st: &DataTableState<T>, cols: &[TableColumn<T>]| {
            st.toggle_sort_async(col_idx, cols);
        });
    data_table_inner(theme, state, columns, row_height, on_row_select, &trigger)
}

type SortTriggerFn<T> = Rc<dyn Fn(usize, &DataTableState<T>, &[TableColumn<T>])>;

fn data_table_inner<T: 'static>(
    theme: Theme,
    state: DataTableState<T>,
    columns: Vec<TableColumn<T>>,
    row_height: f32,
    on_row_select: impl Fn(usize) + 'static,
    on_sort_click: &SortTriggerFn<T>,
) -> View {
    let cols_rc = Rc::new(columns);
    let on_select_rc: Rc<dyn Fn(usize)> = Rc::new(on_row_select);

    // Sticky sortable & resizable header bar
    let mut header = row()
        .w_full()
        .h(34.0)
        .align_center()
        .bind_bg(move || theme.get().surface_elevated)
        .bind_border(1.0, move || theme.get().border_subtle)
        .clip();

    for (col_idx, col_def) in cols_rc.iter().enumerate() {
        let col_w = state.col_widths[col_idx];
        let header_title = col_def.header.clone();
        let align = col_def.align;
        let sortable = col_def.sortable;
        let resizable = col_def.resizable;
        let min_w = col_def.min_width;
        let max_w = col_def.max_width;
        let init_w = col_def.initial_width;
        let st_sort = state.clone();
        let cols_sort = Rc::clone(&cols_rc);

        let cell_justify = match align {
            TextAlign::Start => Justify::Start,
            TextAlign::Center => Justify::Center,
            TextAlign::End => Justify::End,
        };
        let mut cell_btn = row()
            .h_full()
            .px(10.0)
            .align_center()
            .justify(cell_justify)
            .bind_width(move || Length::Px(col_w.get()))
            .clip()
            .child(
                text("")
                    .font_size(12.0)
                    .font_weight(650)
                    .text_align(align)
                    .text_wrap(TextWrap::NoWrap)
                    .trim_text_box()
                    .bind_text(move || {
                        let suffix = match state.sort.get() {
                            Some((c, dir)) if c == col_idx => dir.glyph(),
                            _ => "",
                        };
                        format!("{header_title}{suffix}")
                    })
                    .bind_text_color(move || {
                        let t = theme.get();
                        if matches!(state.sort.get(), Some((c, d)) if c == col_idx && d != ColumnSort::None)
                        {
                            t.accent
                        } else {
                            t.text_muted
                        }
                    }),
            );

        if sortable {
            let sort_trigger = Rc::clone(on_sort_click);
            cell_btn = cell_btn
                .cursor(CursorShape::Pointer)
                .aria_label(format!("Sort by {}", col_def.header))
                .bind_hover_bg(move || theme.get().surface_hover)
                .on_click(move || sort_trigger(col_idx, &st_sort, &cols_sort));
        }

        header = header.child(cell_btn);

        if resizable {
            let drag_origin = Rc::new(Cell::new((0.0_f32, init_w)));
            let d_down = Rc::clone(&drag_origin);
            let d_move = Rc::clone(&drag_origin);
            let res_hover = create_signal(false);

            let resizer = col()
                .w(6.0)
                .h_full()
                .align_center()
                .justify_center()
                .role(Role::Separator)
                .aria_label(format!("Resize {} column", col_def.header))
                .cursor(CursorShape::EwResize)
                .hit_slop(Edges::symmetric(3.0, 0.0))
                .on_hover(move |h| res_hover.set(h))
                .on_pointer_down(move |pos, _| {
                    d_down.set((pos.x, col_w.get_untracked()));
                })
                .on_pointer_move(move |pos, _| {
                    let (start_x, start_w) = d_move.get();
                    col_w.set((start_w + (pos.x - start_x)).clamp(min_w, max_w));
                })
                .on_double_click(move || col_w.set(init_w.clamp(min_w, max_w)))
                .child(col().w(1.5).h(16.0).rounded(1.0).bind_bg(move || {
                    let t = theme.get();
                    if res_hover.get() {
                        t.accent
                    } else {
                        t.border_subtle
                    }
                }));
            header = header.child(resizer);
        }
    }

    // Virtualized body (`O(visible)` materialized rows)
    let st_body = state.clone();
    let cols_body = Rc::clone(&cols_rc);
    let cb_body = Rc::clone(&on_select_rc);
    let body = virtual_list(
        state.row_count.get_untracked(),
        row_height,
        false,
        move |visual_idx| {
            let indices = st_body.sorted_indices.get_untracked();
            let rows = st_body.rows.get_untracked();
            let Some(&raw_idx) = indices.get(visual_idx) else {
                return row().w_full().h(row_height);
            };
            let Some(item) = rows.get(raw_idx) else {
                return row().w_full().h(row_height);
            };

            let sel_sig = st_body.selected_visual_row;
            let cb_row = Rc::clone(&cb_body);
            let is_alt = visual_idx % 2 == 1;

            let mut rview = row()
                .w_full()
                .h(row_height)
                .align_center()
                .cursor(CursorShape::Pointer)
                .role(Role::ListItem)
                .clip()
                .bind_bg(move || {
                    let t = theme.get();
                    if sel_sig.get() == Some(visual_idx) {
                        t.accent.with_alpha(0.18)
                    } else if is_alt {
                        t.surface.with_alpha(0.55)
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .bind_hover_bg(move || theme.get().surface_hover)
                .on_click(move || {
                    sel_sig.set(Some(visual_idx));
                    cb_row(raw_idx);
                })
                .focusable(false);

            for (c_idx, c_def) in cols_body.iter().enumerate() {
                let col_w = st_body.col_widths[c_idx];
                let val = (c_def.cell_text)(item);
                let align = c_def.align;
                let extra_spacer = if c_def.resizable { 6.0 } else { 0.0 };
                let cell_justify = match align {
                    TextAlign::Start => Justify::Start,
                    TextAlign::Center => Justify::Center,
                    TextAlign::End => Justify::End,
                };
                rview = rview.child(
                    row()
                        .h_full()
                        .px(10.0)
                        .align_center()
                        .justify(cell_justify)
                        .bind_width(move || Length::Px(col_w.get() + extra_spacer))
                        .clip()
                        .child(
                            text(val)
                                .font_size(13.0)
                                .text_align(align)
                                .text_wrap(TextWrap::NoWrap)
                                .trim_text_box()
                                .bind_text_color(move || theme.get().text),
                        ),
                );
            }
            rview
        },
    )
    .w_full()
    .flex_grow(1.0)
    .bind_virtual_count(state.row_count.read_only())
    .bind_virtual_rebuild(state.version)
    .bind_virtual_scroll_to(state.selected_visual_row);

    // Keyboard row navigation (`ArrowUp`/`ArrowDown`/`PageUp`/`PageDown`/`Home`/`End`)
    let st_key = state;
    let cb_key = on_select_rc;
    col()
        .w_full()
        .h_full()
        .role(Role::Table)
        .aria_label("Data table")
        .focusable(true)
        .rounded(theme.get_untracked().radius_md)
        .bind_bg(move || theme.get().surface)
        .bind_border(1.0, move || theme.get().border_subtle)
        .clip()
        .on_key(move |key, _| {
            let count = st_key.row_count.get_untracked();
            if count == 0 {
                return false;
            }
            let cur = st_key.selected_visual_row.get_untracked().unwrap_or(0);
            let next = match key {
                Key::ArrowDown => (cur + 1).min(count - 1),
                Key::ArrowUp => cur.saturating_sub(1),
                Key::PageDown => (cur + 10).min(count - 1),
                Key::PageUp => cur.saturating_sub(10),
                Key::Home => 0,
                Key::End => count - 1,
                Key::Enter => {
                    if let Some(raw) = st_key.raw_index_at(cur) {
                        cb_key(raw);
                    }
                    return true;
                }
                _ => return false,
            };
            st_key.selected_visual_row.set(Some(next));
            if let Some(raw) = st_key.raw_index_at(next) {
                cb_key(raw);
            }
            true
        })
        .child(header)
        .child(body)
}
