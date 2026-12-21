//! Docking & tiling workspace manager (`DockTree`) supporting nested horizontal/vertical splits,
//! drag-and-drop tab reparenting, detaching tabs into separate native OS windows (via
//! [`crate::WindowManager`]), and zero-dependency JSON persistence for `iney-storage`.

mod serde;
#[cfg(test)]
mod tests;

use std::num::NonZeroU32;

use iney_math::{Color, Rect};
use iney_platform::{WindowConfig, WindowId};
use iney_reactive::Signal;

use crate::app::{PerfTelemetry, WindowHandle, WindowManager};
use crate::builder::View;
use crate::scene::Scene;

/// Unique non-zero identifier for a tabbed pane leaf inside a [`DockTree`].
///
/// Backed by [`NonZeroU32`] so `Option<PaneId>` is 4 bytes (no enum tag bloat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PaneId(pub NonZeroU32);

impl PaneId {
    /// Initial root pane identifier (`1`).
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    #[inline]
    #[must_use]
    pub const fn new(id: u32) -> Option<Self> {
        match NonZeroU32::new(id) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

/// Unique non-zero identifier for a resizable split node inside a [`DockTree`].
///
/// Backed by [`NonZeroU32`] so `Option<SplitId>` is 4 bytes (no enum tag bloat).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SplitId(pub NonZeroU32);

impl SplitId {
    /// Initial split identifier (`1`).
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    #[inline]
    #[must_use]
    pub const fn new(id: u32) -> Option<Self> {
        match NonZeroU32::new(id) {
            Some(nz) => Some(Self(nz)),
            None => None,
        }
    }

    #[inline]
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

const _: () = {
    assert!(size_of::<Option<PaneId>>() == 4);
    assert!(size_of::<Option<SplitId>>() == 4);
};

/// Split orientation of a [`DockNode::Split`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplitAxis {
    /// Side-by-side (`first` on left, `second` on right).
    Horizontal,
    /// Stacked (`first` on top, `second` on bottom).
    Vertical,
}

/// Target region when dropping a dragged tab onto a docking pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DropZone {
    /// Merge tab into the target pane's tab strip.
    Center,
    Left,
    Right,
    Top,
    Bottom,
}

/// Single tab header metadata stored inside a [`DockNode::Tabs`] pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockTab {
    pub id: String,
    pub title: String,
    pub closable: bool,
}

impl DockTab {
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            closable: true,
        }
    }

    #[must_use]
    pub const fn closable(mut self, closable: bool) -> Self {
        self.closable = closable;
        self
    }
}

/// Recursive binary split / tabbed pane node in a [`DockTree`].
#[derive(Debug, Clone, PartialEq)]
pub enum DockNode {
    Tabs {
        id: PaneId,
        tabs: Vec<DockTab>,
        active: usize,
    },
    Split {
        id: SplitId,
        axis: SplitAxis,
        ratio: f32,
        first: Box<Self>,
        second: Box<Self>,
    },
}

/// Complete docking/tiling workspace tree with layout computation, drag-drop tab moves,
/// multi-window tab detaching, and JSON persistence.
#[derive(Debug, Clone, PartialEq)]
pub struct DockTree {
    pub(super) root: Option<DockNode>,
    pub(super) next_pane_id: u32,
    pub(super) next_split_id: u32,
}

impl Default for DockTree {
    fn default() -> Self {
        Self {
            root: None,
            next_pane_id: 1,
            next_split_id: 1,
        }
    }
}

#[inline]
pub(super) fn clamp_ratio(ratio: f32) -> f32 {
    if ratio.is_finite() {
        ratio.clamp(0.1, 0.9)
    } else {
        0.5
    }
}

impl DockTree {
    /// Creates a workspace initialized with a single empty tabbed pane (`PaneId(1)`).
    #[must_use]
    pub fn new() -> Self {
        Self::single_pane(Vec::new())
    }

    /// Creates a workspace initialized with a single tabbed pane.
    #[must_use]
    pub fn single_pane(tabs: Vec<DockTab>) -> Self {
        Self {
            root: Some(DockNode::Tabs {
                id: PaneId::FIRST,
                tabs,
                active: 0,
            }),
            next_pane_id: 2,
            next_split_id: 1,
        }
    }

    /// Returns all pane IDs currently present in this workspace in left-to-right order.
    #[must_use]
    pub fn all_pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            collect_pane_ids(root, &mut out);
        }
        out
    }

    /// Inserts `tab` into `pane` (activating it if a tab with the same `id` already exists),
    /// recreating a root pane automatically if the workspace was empty.
    pub fn add_tab(&mut self, pane: PaneId, tab: DockTab) -> bool {
        if self.root.is_none() {
            self.root = Some(DockNode::Tabs {
                id: pane,
                tabs: vec![tab],
                active: 0,
            });
            self.next_pane_id = self.next_pane_id.max(pane.get().saturating_add(1));
            return true;
        }
        if let Some(root) = &mut self.root {
            if activate_tab(root, pane, &tab.id) {
                return true;
            }
            return insert_tab_into_pane(root, pane, tab);
        }
        false
    }

    /// Returns the slice of tabs inside `pane` (empty if `pane` does not exist).
    #[must_use]
    pub fn tabs_in(&self, pane: PaneId) -> &[DockTab] {
        match self.pane(pane) {
            Some(DockNode::Tabs { tabs, .. }) => tabs.as_slice(),
            _ => &[],
        }
    }

    /// Returns the currently active tab inside `pane`, if any.
    #[must_use]
    pub fn active_tab_in(&self, pane: PaneId) -> Option<&DockTab> {
        match self.pane(pane) {
            Some(DockNode::Tabs { tabs, active, .. }) => tabs.get(*active).or_else(|| tabs.first()),
            _ => None,
        }
    }

    /// Detaches and returns `tab_id` from this docking workspace (collapsing empty splits),
    /// enabling high-level callers (such as `iney::AppContext::open_utility_window`) to host
    /// the detached tab in a separate OS window.
    pub fn detach_tab(&mut self, tab_id: &str) -> Option<DockTab> {
        let root = self.root.take()?;
        let (removed, remaining) = remove_tab(root, tab_id, false);
        self.root = remaining;
        removed
    }

    #[must_use]
    pub const fn root(&self) -> Option<&DockNode> {
        self.root.as_ref()
    }

    fn alloc_pane(&mut self) -> PaneId {
        let raw = self.next_pane_id.max(1);
        let id = PaneId(NonZeroU32::new(raw).expect("pane id is non-zero"));
        self.next_pane_id = raw.saturating_add(1);
        id
    }

    fn alloc_split(&mut self) -> SplitId {
        let raw = self.next_split_id.max(1);
        let id = SplitId(NonZeroU32::new(raw).expect("split id is non-zero"));
        self.next_split_id = raw.saturating_add(1);
        id
    }

    /// Splits `target` pane along `axis` (`ratio` clamped to `0.1..=0.9`), placing `new_tabs`
    /// into the newly created sibling pane and returning its [`PaneId`].
    pub fn split_pane(
        &mut self,
        target: PaneId,
        axis: SplitAxis,
        ratio: f32,
        new_tabs: Vec<DockTab>,
    ) -> Option<PaneId> {
        self.pane(target)?;
        let new_pane_id = self.alloc_pane();
        let split_id = self.alloc_split();
        let ratio = clamp_ratio(ratio);
        let root = self.root.as_mut()?;
        if split_node(
            root,
            target,
            axis,
            ratio,
            split_id,
            new_pane_id,
            new_tabs,
            false,
        ) {
            Some(new_pane_id)
        } else {
            None
        }
    }

    /// Resizes a split divider (`ratio` clamped to `0.1..=0.9`).
    pub fn resize_split(&mut self, split_id: SplitId, ratio: f32) -> bool {
        let ratio = clamp_ratio(ratio);
        self.root
            .as_mut()
            .is_some_and(|n| set_split_ratio(n, split_id, ratio))
    }

    /// Activates `tab_id` inside `pane`.
    pub fn set_active_tab(&mut self, pane: PaneId, tab_id: &str) -> bool {
        self.root
            .as_mut()
            .is_some_and(|n| activate_tab(n, pane, tab_id))
    }

    /// Closes `tab_id` (if `closable == true`) and collapses empty panes/splits automatically.
    pub fn close_tab(&mut self, tab_id: &str) -> bool {
        let Some(root) = self.root.take() else {
            return false;
        };
        let (removed, next_root) = remove_tab(root, tab_id, true);
        self.root = next_root;
        removed.is_some()
    }

    /// Moves an existing tab (by `tab_id`) to `target` pane at `zone` (merging into `Center` or
    /// creating a new `Left`/`Right`/`Top`/`Bottom` split), collapsing empty source panes.
    pub fn move_tab(&mut self, tab_id: &str, target: PaneId, zone: DropZone) -> bool {
        // Validate `target` exists before removing `tab_id` (so an invalid target cannot drop the
        // tab), and avoid collapsing `target` out from under itself when moving its sole tab.
        if self.pane(target).is_none() || self.pane_contains_only_tab(target, tab_id) {
            return false;
        }
        let Some(root) = self.root.take() else {
            return false;
        };
        let (removed, remaining) = remove_tab(root, tab_id, false);
        let Some(tab) = removed else {
            self.root = remaining;
            return false;
        };
        let Some(mut next_root) = remaining else {
            self.root = Some(DockNode::Tabs {
                id: target,
                tabs: vec![tab],
                active: 0,
            });
            return true;
        };

        let ok = match zone {
            DropZone::Center => insert_tab_into_pane(&mut next_root, target, tab),
            DropZone::Left | DropZone::Right | DropZone::Top | DropZone::Bottom => {
                let (axis, place_first) = match zone {
                    DropZone::Left => (SplitAxis::Horizontal, true),
                    DropZone::Right => (SplitAxis::Horizontal, false),
                    DropZone::Top => (SplitAxis::Vertical, true),
                    DropZone::Bottom => (SplitAxis::Vertical, false),
                    DropZone::Center => unreachable!(),
                };
                let new_pane = self.alloc_pane();
                let split_id = self.alloc_split();
                split_node(
                    &mut next_root,
                    target,
                    axis,
                    0.5,
                    split_id,
                    new_pane,
                    vec![tab],
                    place_first,
                )
            }
        };
        self.root = Some(next_root);
        ok
    }

    /// Detaches `tab_id` out of this docking workspace and spawns it in a native secondary OS
    /// window via [`WindowManager`] (sharing the app's GPU device, text atlas, and root context!).
    pub fn detach_tab_to_window(
        &mut self,
        tab_id: &str,
        window_manager: &WindowManager,
        mut config: WindowConfig,
        clear_color: Color,
        build: impl FnOnce(DockTab, WindowId, Signal<PerfTelemetry>, &Scene) -> View + 'static,
    ) -> Option<WindowHandle> {
        let root = self.root.take()?;
        let (removed, remaining) = remove_tab(root, tab_id, false);
        self.root = remaining;
        let tab = removed?;
        if config.title.is_empty() || config.title == "iney" {
            config.title.clone_from(&tab.title);
        }
        Some(
            window_manager.open_window(config, clear_color, move |wid, tel, scene| {
                build(tab, wid, tel, scene)
            }),
        )
    }

    /// Computes exact screen rectangles for every visible pane inside `bounds` with divider `gap`.
    #[must_use]
    pub fn compute_layout(&self, bounds: Rect, gap: f32) -> Vec<(PaneId, Rect)> {
        let mut out = Vec::new();
        if let Some(root) = &self.root {
            layout_node(root, bounds, gap.max(0.0), &mut out);
        }
        out
    }

    /// Finds a pane by [`PaneId`].
    #[must_use]
    pub fn pane(&self, id: PaneId) -> Option<&DockNode> {
        self.root.as_ref().and_then(|n| find_pane(n, id))
    }

    fn pane_contains_only_tab(&self, pane_id: PaneId, tab_id: &str) -> bool {
        matches!(
            self.pane(pane_id),
            Some(DockNode::Tabs { tabs, .. }) if tabs.len() == 1 && tabs[0].id == tab_id
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn split_node(
    node: &mut DockNode,
    target: PaneId,
    axis: SplitAxis,
    ratio: f32,
    split_id: SplitId,
    new_pane_id: PaneId,
    new_tabs: Vec<DockTab>,
    place_new_first: bool,
) -> bool {
    match node {
        DockNode::Tabs { id, .. } if *id == target => {
            let existing = std::mem::replace(
                node,
                DockNode::Tabs {
                    id: PaneId::FIRST,
                    tabs: Vec::new(),
                    active: 0,
                },
            );
            let new_leaf = DockNode::Tabs {
                id: new_pane_id,
                tabs: new_tabs,
                active: 0,
            };
            let (first, second) = if place_new_first {
                (new_leaf, existing)
            } else {
                (existing, new_leaf)
            };
            *node = DockNode::Split {
                id: split_id,
                axis,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            };
            true
        }
        DockNode::Tabs { .. } => false,
        DockNode::Split { first, second, .. } => {
            if find_pane(first, target).is_some() {
                split_node(
                    first,
                    target,
                    axis,
                    ratio,
                    split_id,
                    new_pane_id,
                    new_tabs,
                    place_new_first,
                )
            } else {
                split_node(
                    second,
                    target,
                    axis,
                    ratio,
                    split_id,
                    new_pane_id,
                    new_tabs,
                    place_new_first,
                )
            }
        }
    }
}

fn set_split_ratio(node: &mut DockNode, target: SplitId, ratio: f32) -> bool {
    match node {
        DockNode::Tabs { .. } => false,
        DockNode::Split {
            id,
            ratio: r,
            first,
            second,
            ..
        } => {
            if *id == target {
                *r = ratio;
                true
            } else {
                set_split_ratio(first, target, ratio) || set_split_ratio(second, target, ratio)
            }
        }
    }
}

fn activate_tab(node: &mut DockNode, pane: PaneId, tab_id: &str) -> bool {
    match node {
        DockNode::Tabs { id, tabs, active } if *id == pane => {
            if let Some(pos) = tabs.iter().position(|t| t.id == tab_id) {
                *active = pos;
                true
            } else {
                false
            }
        }
        DockNode::Tabs { .. } => false,
        DockNode::Split { first, second, .. } => {
            activate_tab(first, pane, tab_id) || activate_tab(second, pane, tab_id)
        }
    }
}

fn insert_tab_into_pane(node: &mut DockNode, pane: PaneId, tab: DockTab) -> bool {
    match node {
        DockNode::Tabs { id, tabs, active } if *id == pane => {
            tabs.push(tab);
            *active = tabs.len() - 1;
            true
        }
        DockNode::Tabs { .. } => false,
        DockNode::Split { first, second, .. } => {
            if find_pane(first, pane).is_some() {
                insert_tab_into_pane(first, pane, tab)
            } else {
                insert_tab_into_pane(second, pane, tab)
            }
        }
    }
}

fn remove_tab(
    node: DockNode,
    tab_id: &str,
    respect_closable: bool,
) -> (Option<DockTab>, Option<DockNode>) {
    match node {
        DockNode::Tabs {
            id,
            mut tabs,
            mut active,
        } => {
            if let Some(pos) = tabs.iter().position(|t| t.id == tab_id) {
                if respect_closable && !tabs[pos].closable {
                    return (None, Some(DockNode::Tabs { id, tabs, active }));
                }
                let removed = tabs.remove(pos);
                if tabs.is_empty() {
                    return (Some(removed), None);
                }
                if pos < active {
                    active -= 1;
                }
                if active >= tabs.len() {
                    active = tabs.len() - 1;
                }
                (Some(removed), Some(DockNode::Tabs { id, tabs, active }))
            } else {
                (None, Some(DockNode::Tabs { id, tabs, active }))
            }
        }
        DockNode::Split {
            id,
            axis,
            ratio,
            first,
            second,
        } => {
            let (rem_first, next_first) = remove_tab(*first, tab_id, respect_closable);
            if rem_first.is_some() {
                let collapsed = match next_first {
                    Some(f) => Some(DockNode::Split {
                        id,
                        axis,
                        ratio,
                        first: Box::new(f),
                        second,
                    }),
                    None => Some(*second),
                };
                return (rem_first, collapsed);
            }
            let first_box = Box::new(next_first.expect("unchanged first branch"));
            let (rem_second, next_second) = remove_tab(*second, tab_id, respect_closable);
            let collapsed = match next_second {
                Some(s) => Some(DockNode::Split {
                    id,
                    axis,
                    ratio,
                    first: first_box,
                    second: Box::new(s),
                }),
                None => Some(*first_box),
            };
            (rem_second, collapsed)
        }
    }
}

fn find_pane(node: &DockNode, target: PaneId) -> Option<&DockNode> {
    match node {
        DockNode::Tabs { id, .. } if *id == target => Some(node),
        DockNode::Tabs { .. } => None,
        DockNode::Split { first, second, .. } => {
            find_pane(first, target).or_else(|| find_pane(second, target))
        }
    }
}

fn collect_pane_ids(node: &DockNode, out: &mut Vec<PaneId>) {
    match node {
        DockNode::Tabs { id, .. } => out.push(*id),
        DockNode::Split { first, second, .. } => {
            collect_pane_ids(first, out);
            collect_pane_ids(second, out);
        }
    }
}

fn layout_node(node: &DockNode, bounds: Rect, gap: f32, out: &mut Vec<(PaneId, Rect)>) {
    match node {
        DockNode::Tabs { id, .. } => out.push((*id, bounds)),
        DockNode::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } => {
            let r = clamp_ratio(*ratio);
            let (r1, r2) = match axis {
                SplitAxis::Horizontal => {
                    let avail = (bounds.width() - gap).max(0.0);
                    let w1 = avail * r;
                    let w2 = (avail - w1).max(0.0);
                    (
                        Rect::new(bounds.x(), bounds.y(), w1, bounds.height()),
                        Rect::new(bounds.x() + w1 + gap, bounds.y(), w2, bounds.height()),
                    )
                }
                SplitAxis::Vertical => {
                    let avail = (bounds.height() - gap).max(0.0);
                    let h1 = avail * r;
                    let h2 = (avail - h1).max(0.0);
                    (
                        Rect::new(bounds.x(), bounds.y(), bounds.width(), h1),
                        Rect::new(bounds.x(), bounds.y() + h1 + gap, bounds.width(), h2),
                    )
                }
            };
            layout_node(first, r1, gap, out);
            layout_node(second, r2, gap, out);
        }
    }
}
