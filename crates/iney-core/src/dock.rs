//! Docking & tiling workspace manager (`DockTree`) supporting nested horizontal/vertical splits,
//! drag-and-drop tab reparenting, detaching tabs into separate native OS windows (via
//! [`crate::WindowManager`]), and zero-dependency JSON persistence for `iney-storage`.

use std::fmt::Write as _;
use std::io;

use iney_math::{Color, Rect};
use iney_platform::{WindowConfig, WindowId};
use iney_reactive::Signal;

use crate::app::{PerfTelemetry, WindowHandle, WindowManager};
use crate::builder::View;
use crate::scene::Scene;

/// Unique identifier for a tabbed pane leaf inside a [`DockTree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PaneId(pub u32);

/// Unique identifier for a resizable split node inside a [`DockTree`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SplitId(pub u32);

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
    root: Option<DockNode>,
    next_pane_id: u32,
    next_split_id: u32,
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
                id: PaneId(1),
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
            self.next_pane_id = self.next_pane_id.max(pane.0.saturating_add(1));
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
        let id = PaneId(self.next_pane_id);
        self.next_pane_id = self.next_pane_id.saturating_add(1);
        id
    }

    fn alloc_split(&mut self) -> SplitId {
        let id = SplitId(self.next_split_id);
        self.next_split_id = self.next_split_id.saturating_add(1);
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
        let new_pane_id = self.alloc_pane();
        let split_id = self.alloc_split();
        let ratio = ratio.clamp(0.1, 0.9);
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
        let ratio = ratio.clamp(0.1, 0.9);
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
        // Avoid collapsing target pane out from under itself if moving its only tab onto itself.
        if self.pane_contains_only_tab(target, tab_id) {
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

    /// Serializes the docking workspace layout to compact JSON (ready for `iney-storage::KvStore`).
    #[must_use]
    pub fn to_json(&self) -> String {
        let mut out = String::with_capacity(256);
        let _ = write!(
            out,
            "{{\"next_pane_id\":{},\"next_split_id\":{},\"root\":",
            self.next_pane_id, self.next_split_id
        );
        match &self.root {
            Some(node) => encode_node_json(node, &mut out),
            None => out.push_str("null"),
        }
        out.push('}');
        out
    }

    /// Restores a docking workspace layout from JSON produced by [`Self::to_json`].
    pub fn from_json(raw: &str) -> io::Result<Self> {
        let mut p = JsonCursor::new(raw);
        let tree = p.parse_tree()?;
        p.skip_ws();
        if !p.is_eof() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "trailing bytes after DockTree JSON",
            ));
        }
        Ok(tree)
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
                    id: PaneId(0),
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
            if split_node(
                first,
                target,
                axis,
                ratio,
                split_id,
                new_pane_id,
                new_tabs.clone(),
                place_new_first,
            ) {
                true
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
            let r = ratio.clamp(0.1, 0.9);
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

fn push_json_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn encode_node_json(node: &DockNode, out: &mut String) {
    match node {
        DockNode::Tabs { id, tabs, active } => {
            let _ = write!(
                out,
                "{{\"type\":\"tabs\",\"id\":{},\"active\":{},\"tabs\":[",
                id.0, active
            );
            for (i, t) in tabs.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str("{\"id\":");
                push_json_str(&t.id, out);
                out.push_str(",\"title\":");
                push_json_str(&t.title, out);
                let _ = write!(out, ",\"closable\":{}}}", t.closable);
            }
            out.push_str("]}");
        }
        DockNode::Split {
            id,
            axis,
            ratio,
            first,
            second,
        } => {
            let ax = match axis {
                SplitAxis::Horizontal => "h",
                SplitAxis::Vertical => "v",
            };
            let _ = write!(
                out,
                "{{\"type\":\"split\",\"id\":{},\"axis\":\"{}\",\"ratio\":{:.4},\"first\":",
                id.0, ax, ratio
            );
            encode_node_json(first, out);
            out.push_str(",\"second\":");
            encode_node_json(second, out);
            out.push('}');
        }
    }
}

struct JsonCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonCursor<'a> {
    const fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn is_eof(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect(&mut self, expected: u8) -> io::Result<()> {
        self.skip_ws();
        if self.bytes.get(self.pos) == Some(&expected) {
            self.pos += 1;
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "expected '{}' in DockTree JSON at {}",
                    expected as char, self.pos
                ),
            ))
        }
    }

    fn parse_str(&mut self) -> io::Result<String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return Ok(out);
            }
            if b == b'\\' {
                let esc = *self.bytes.get(self.pos).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::UnexpectedEof, "truncated escape")
                })?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "unsupported JSON escape",
                        ));
                    }
                }
            } else {
                let start = self.pos - 1;
                while self.pos < self.bytes.len()
                    && self.bytes[self.pos] != b'"'
                    && self.bytes[self.pos] != b'\\'
                {
                    self.pos += 1;
                }
                let slice = std::str::from_utf8(&self.bytes[start..self.pos])
                    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid utf-8"))?;
                out.push_str(slice);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "unterminated string",
        ))
    }

    fn parse_num(&mut self) -> io::Result<f64> {
        self.skip_ws();
        let start = self.pos;
        while self.pos < self.bytes.len()
            && (self.bytes[self.pos].is_ascii_digit()
                || matches!(self.bytes[self.pos], b'-' | b'.' | b'e' | b'E' | b'+'))
        {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid number"))?;
        s.parse::<f64>()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid number"))
    }

    fn parse_bool(&mut self) -> io::Result<bool> {
        self.skip_ws();
        if self.bytes[self.pos..].starts_with(b"true") {
            self.pos += 4;
            Ok(true)
        } else if self.bytes[self.pos..].starts_with(b"false") {
            self.pos += 5;
            Ok(false)
        } else {
            Err(io::Error::new(io::ErrorKind::InvalidData, "expected bool"))
        }
    }

    fn parse_tree(&mut self) -> io::Result<DockTree> {
        self.expect(b'{')?;
        let mut next_pane_id = 1_u32;
        let mut next_split_id = 1_u32;
        let mut root = None;
        loop {
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = self.parse_str()?;
            self.expect(b':')?;
            match key.as_str() {
                "next_pane_id" => next_pane_id = self.parse_num()? as u32,
                "next_split_id" => next_split_id = self.parse_num()? as u32,
                "root" => {
                    self.skip_ws();
                    if self.bytes[self.pos..].starts_with(b"null") {
                        self.pos += 4;
                        root = None;
                    } else {
                        root = Some(self.parse_node(0)?);
                    }
                }
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected DockTree key '{key}'"),
                    ));
                }
            }
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        Ok(DockTree {
            root,
            next_pane_id: next_pane_id.max(1),
            next_split_id: next_split_id.max(1),
        })
    }

    fn parse_node(&mut self, depth: usize) -> io::Result<DockNode> {
        if depth > 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "DockTree nesting exceeds 64 levels",
            ));
        }
        self.expect(b'{')?;
        let mut kind = String::new();
        let mut id = 0_u32;
        let mut active = 0_usize;
        let mut tabs = Vec::new();
        let mut axis = SplitAxis::Horizontal;
        let mut ratio = 0.5_f32;
        let mut first = None;
        let mut second = None;

        loop {
            if self.peek() == Some(b'}') {
                self.pos += 1;
                break;
            }
            let key = self.parse_str()?;
            self.expect(b':')?;
            match key.as_str() {
                "type" => kind = self.parse_str()?,
                "id" => id = self.parse_num()? as u32,
                "active" => active = self.parse_num()? as usize,
                "tabs" => tabs = self.parse_tabs()?,
                "axis" => {
                    let s = self.parse_str()?;
                    axis = if s == "v" {
                        SplitAxis::Vertical
                    } else {
                        SplitAxis::Horizontal
                    };
                }
                "ratio" => ratio = (self.parse_num()? as f32).clamp(0.1, 0.9),
                "first" => first = Some(Box::new(self.parse_node(depth + 1)?)),
                "second" => second = Some(Box::new(self.parse_node(depth + 1)?)),
                _ => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("unexpected DockNode key '{key}'"),
                    ));
                }
            }
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }

        match kind.as_str() {
            "tabs" => {
                let active = if tabs.is_empty() {
                    0
                } else {
                    active.min(tabs.len() - 1)
                };
                Ok(DockNode::Tabs {
                    id: PaneId(id),
                    tabs,
                    active,
                })
            }
            "split" => Ok(DockNode::Split {
                id: SplitId(id),
                axis,
                ratio,
                first: first.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "split missing first child")
                })?,
                second: second.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "split missing second child")
                })?,
            }),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown DockNode type '{other}'"),
            )),
        }
    }

    fn parse_tabs(&mut self) -> io::Result<Vec<DockTab>> {
        self.expect(b'[')?;
        let mut out = Vec::new();
        loop {
            if self.peek() == Some(b']') {
                self.pos += 1;
                break;
            }
            self.expect(b'{')?;
            let mut id = String::new();
            let mut title = String::new();
            let mut closable = true;
            loop {
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    break;
                }
                let k = self.parse_str()?;
                self.expect(b':')?;
                match k.as_str() {
                    "id" => id = self.parse_str()?,
                    "title" => title = self.parse_str()?,
                    "closable" => closable = self.parse_bool()?,
                    _ => {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!("unexpected DockTab key '{k}'"),
                        ));
                    }
                }
                if self.peek() == Some(b',') {
                    self.pos += 1;
                }
            }
            out.push(DockTab {
                id,
                title,
                closable,
            });
            if self.peek() == Some(b',') {
                self.pos += 1;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HeadlessApp, col, text};

    #[test]
    fn dock_tree_splits_moves_persists_json_and_detaches_to_multi_window() {
        iney_reactive::reset_runtime();
        let mut dock = DockTree::single_pane(vec![
            DockTab::new("editor", "main.rs").closable(false),
            DockTab::new("console", "Terminal"),
        ]);
        let right = dock
            .split_pane(
                PaneId(1),
                SplitAxis::Horizontal,
                0.7,
                vec![DockTab::new("inspector", "Inspector")],
            )
            .expect("split right");

        // Layout divides 1000px minus 4px gap into 70% / 30%.
        let rects = dock.compute_layout(Rect::new(0.0, 0.0, 1004.0, 600.0), 4.0);
        assert_eq!(rects.len(), 2);
        assert!((rects[0].1.width() - 700.0).abs() < 0.5);
        assert!((rects[1].1.width() - 300.0).abs() < 0.5);

        // Move "console" tab to bottom of right pane -> creates vertical split!
        assert!(dock.move_tab("console", right, DropZone::Bottom));
        assert_eq!(
            dock.compute_layout(Rect::new(0.0, 0.0, 1000.0, 600.0), 4.0)
                .len(),
            3
        );

        // Non-closable tab resists close_tab.
        assert!(!dock.close_tab("editor"));

        // JSON persistence round-trips identically!
        let json = dock.to_json();
        let restored = DockTree::from_json(&json).expect("restore DockTree JSON");
        assert_eq!(restored, dock);

        // Detach "inspector" tab straight into a secondary native window via WindowManager!
        let mut app = HeadlessApp::new(800, 600, 1.0, Color::BLACK, |_, _| col());
        let wm = app.window_manager();
        let handle = dock
            .detach_tab_to_window(
                "inspector",
                &wm,
                WindowConfig::default(),
                Color::BLACK,
                |tab, _, _, _| col().child(text(tab.title)),
            )
            .expect("detached tab handle");
        app.render_all_windows().expect("render detached window");
        assert_eq!(app.window_count(), 2);
        let detached_id = handle.id().expect("detached WindowId");
        assert_eq!(app.window_title(detached_id), Some("Inspector"));
        // Collapsing the emptied pane reduced dock panes from 3 back to 2!
        assert_eq!(
            dock.compute_layout(Rect::new(0.0, 0.0, 1000.0, 600.0), 4.0)
                .len(),
            2
        );
    }
}
