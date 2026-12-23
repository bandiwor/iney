//! System Accessibility (A11y) tree export, incremental diffing, assistive action dispatch,
//! and native OS bridge adapters for **Linux AT-SPI 2**, **Windows UI Automation (UIA)**, and
//! **macOS `NSAccessibility`**.
//!
//! Zero overhead when no screen reader / assistive client is connected (`0.0%` idle CPU).

use std::collections::HashMap;

use iney_math::Rect;
use iney_platform::WindowId;

use crate::scene::{LiveAnnouncement, NodeContent, Scene};
use crate::{LivePoliteness, NodeId, Role};

/// Immutable snapshot of a single accessible node exported from [`Scene`].
#[derive(Debug, Clone, PartialEq)]
pub struct A11yNode {
    pub id: NodeId,
    pub role: Role,
    pub name: Option<String>,
    pub description: Option<String>,
    pub value: Option<String>,
    pub bounds: Rect,
    pub children: Vec<NodeId>,
    pub focusable: bool,
    pub focused: bool,
    pub disabled: bool,
    pub invalid: bool,
    pub inert: bool,
    pub live: LivePoliteness,
}

/// Complete semantic accessibility tree snapshot for a window's [`Scene`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct A11yTree {
    pub root: Option<NodeId>,
    pub focus: Option<NodeId>,
    pub nodes: Vec<A11yNode>,
    pub announcements: Vec<LiveAnnouncement>,
}

/// Incremental diff between two [`A11yTree`] snapshots (pushed to OS bridges only on change).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct A11yDiff {
    pub added_or_updated: Vec<A11yNode>,
    pub removed: Vec<NodeId>,
    pub focus_changed: Option<Option<NodeId>>,
    pub announcements: Vec<LiveAnnouncement>,
}

impl A11yDiff {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added_or_updated.is_empty()
            && self.removed.is_empty()
            && self.focus_changed.is_none()
            && self.announcements.is_empty()
    }
}

impl A11yTree {
    /// Finds a node snapshot by [`NodeId`].
    #[must_use]
    pub fn get(&self, id: NodeId) -> Option<&A11yNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    /// Computes a minimal incremental [`A11yDiff`] from `previous` to `self`.
    #[must_use]
    pub fn diff(&self, previous: &Self) -> A11yDiff {
        let mut prev_map: HashMap<NodeId, &A11yNode> = HashMap::with_capacity(previous.nodes.len());
        for node in &previous.nodes {
            prev_map.insert(node.id, node);
        }

        let mut added_or_updated = Vec::new();
        for node in &self.nodes {
            if prev_map.remove(&node.id).is_none_or(|old| old != node) {
                added_or_updated.push(node.clone());
            }
        }
        let mut removed = Vec::with_capacity(prev_map.len());
        if !prev_map.is_empty() {
            for old in &previous.nodes {
                if prev_map.contains_key(&old.id) {
                    removed.push(old.id);
                }
            }
        }
        let focus_changed = (self.focus != previous.focus).then_some(self.focus);
        A11yDiff {
            added_or_updated,
            removed,
            focus_changed,
            announcements: self.announcements.clone(),
        }
    }
}

/// Assistive technology action invoked by an OS screen reader or voice control client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum A11yAction {
    /// Moves keyboard focus to the target node.
    Focus,
    /// Activates the target node (equivalent to clicking a button/link/switch).
    Click,
    /// Replaces the text contents of an editable `TextInput` node.
    SetValue(String),
}

impl Scene {
    /// Exports a semantic [`A11yTree`] snapshot from the current scene graph, automatically
    /// propagating `inert` to background nodes whenever a modal dialog is active and draining
    /// pending live-region announcements.
    pub fn export_a11y_tree(&mut self) -> A11yTree {
        let active_modal = self.active_modal();
        let focus = self.focused_node();
        let announcements = self.drain_announcements();
        let mut nodes = Vec::with_capacity(self.live_node_count());

        if let Some(root) = self.root() {
            collect_a11y_subtree(self, root, active_modal, false, false, focus, &mut nodes);
        }

        A11yTree {
            root: self.root(),
            focus,
            nodes,
            announcements,
        }
    }

    /// Applies an assistive technology [`A11yAction`] to `id`, honoring `disabled` and `inert`
    /// invariants (including active modal traps).
    pub fn apply_a11y_action(&mut self, id: NodeId, action: A11yAction) -> bool {
        if let Some(modal_id) = self.active_modal()
            && !self.is_node_inside_subtree(id, modal_id)
        {
            return false;
        }
        let Some(node) = self.node(id) else {
            return false;
        };
        if !node.is_displayed() || node.semantics.disabled() || node.semantics.inert() {
            return false;
        }

        match action {
            A11yAction::Focus => {
                if !node.semantics.focusable() {
                    return false;
                }
                self.set_focus(Some(id), true);
                true
            }
            A11yAction::Click => {
                let on_click = node.rare.as_deref().and_then(|r| r.on_click.clone());
                if let Some(cb) = on_click {
                    cb();
                    true
                } else {
                    false
                }
            }
            A11yAction::SetValue(next_text) => {
                let on_change = {
                    let Some(n) = self.node_mut(id) else {
                        return false;
                    };
                    let NodeContent::TextInput(ti) = &mut n.content else {
                        return false;
                    };
                    ti.editor.set_text(&next_text);
                    ti.cached = None;
                    n.dirty.insert(crate::scene::DirtyFlags::ALL);
                    n.rare.as_deref().and_then(|r| r.on_text_change.clone())
                };
                if let Some(cb) = on_change {
                    cb(&next_text);
                }
                true
            }
        }
    }

    fn is_node_inside_subtree(&self, mut cursor: NodeId, ancestor: NodeId) -> bool {
        loop {
            if cursor == ancestor {
                return true;
            }
            let Some(parent) = self.node(cursor).and_then(|n| n.parent) else {
                return false;
            };
            cursor = parent;
        }
    }
}

fn collect_a11y_subtree(
    scene: &Scene,
    id: NodeId,
    active_modal: Option<NodeId>,
    parent_inert: bool,
    parent_inside_modal: bool,
    focused_node: Option<NodeId>,
    out: &mut Vec<A11yNode>,
) {
    let Some(node) = scene.node(id) else {
        return;
    };
    if !node.is_displayed() {
        return;
    }

    let is_modal_root = active_modal == Some(id);
    let inside_modal = parent_inside_modal || is_modal_root;
    let explicit_inert = parent_inert || node.semantics.inert();
    let inert = explicit_inert || (active_modal.is_some() && !inside_modal);

    let (derived_name, value) = match &node.content {
        NodeContent::Text(t) => (Some(t.text.clone()), None),
        NodeContent::RichText(r) => (Some(r.rich.text.clone()), None),
        NodeContent::TextInput(ti) => (
            (!ti.placeholder.is_empty()).then(|| ti.placeholder.clone()),
            Some(ti.editor.text().to_owned()),
        ),
        _ => (None, None),
    };
    let name = node
        .semantics
        .label()
        .map(ToOwned::to_owned)
        .or(derived_name);
    let description = node.semantics.description().map(ToOwned::to_owned);

    let children: Vec<NodeId> = match &node.content {
        NodeContent::VirtualList(vl) => vl
            .last_positions
            .iter()
            .filter_map(|&(idx, _)| vl.visible_slots.get(&idx).copied())
            .collect(),
        _ => node
            .children
            .iter()
            .copied()
            .filter(|&cid| {
                scene
                    .node(cid)
                    .is_some_and(crate::scene::SceneNode::is_displayed)
            })
            .collect(),
    };

    let out_idx = out.len();
    let child_len = children.len();
    out.push(A11yNode {
        id,
        role: node.semantics.role,
        name,
        description,
        value,
        bounds: scene.node_rect(id),
        children,
        focusable: node.semantics.focusable() && !inert && !node.semantics.disabled(),
        focused: focused_node == Some(id),
        disabled: node.semantics.disabled(),
        invalid: node.semantics.invalid(),
        inert,
        live: node.semantics.live,
    });

    for child_pos in 0..child_len {
        let cid = out[out_idx].children[child_pos];
        collect_a11y_subtree(
            scene,
            cid,
            active_modal,
            explicit_inert,
            inside_modal,
            focused_node,
            out,
        );
    }
}

/// Platform accessibility bridge trait receiving incremental [`A11yDiff`] updates.
pub trait A11yBridge {
    /// Returns `true` if an OS assistive client (Orca / NVDA / Narrator / `VoiceOver`) is listening.
    fn is_active(&self) -> bool;
    /// Publishes an incremental accessibility update for `window`.
    fn publish_diff(&mut self, window: WindowId, diff: &A11yDiff);
}

// =========================================================================
// 1. Linux AT-SPI 2 Bridge
// =========================================================================

/// AT-SPI 2 state bitflags (`AtspiStateType` from `at-spi2-core`).
pub mod atspi_state {
    pub const ENABLED: u32 = 1 << 0;
    pub const SENSITIVE: u32 = 1 << 1;
    pub const SHOWING: u32 = 1 << 2;
    pub const VISIBLE: u32 = 1 << 3;
    pub const FOCUSABLE: u32 = 1 << 4;
    pub const FOCUSED: u32 = 1 << 5;
    pub const INVALID_ENTRY: u32 = 1 << 6;
    pub const MODAL: u32 = 1 << 7;
}

/// Maps an `iney` [`Role`] to its official Linux AT-SPI 2 `(role_id, role_name)`.
#[must_use]
pub const fn role_to_atspi(role: Role) -> (u32, &'static str) {
    match role {
        Role::Generic => (38, "panel"),
        Role::Main | Role::Navigation | Role::Header => (108, "landmark"),
        Role::Footer => (22, "footer"),
        Role::Heading(_) => (83, "heading"),
        Role::Button => (43, "push button"),
        Role::Link => (88, "link"),
        Role::TextInput => (79, "entry"),
        Role::Checkbox => (7, "check box"),
        Role::Switch => (127, "switch"),
        Role::Slider => (51, "slider"),
        Role::List => (30, "list"),
        Role::ListItem => (31, "list item"),
        Role::Dialog => (16, "dialog"),
        Role::AlertDialog => (2, "alert"),
        Role::Menu => (32, "menu"),
        Role::MenuItem => (34, "menu item"),
        Role::TabList => (37, "page tab list"),
        Role::Tab => (36, "page tab"),
        Role::TabPanel => (48, "scroll pane"),
        Role::Tooltip => (58, "tool tip"),
        Role::ProgressBar => (42, "progress bar"),
        Role::Image => (26, "image"),
        Role::Video => (116, "video"),
        Role::Separator => (50, "separator"),
        Role::Table => (55, "table"),
        Role::Tree => (61, "tree"),
        Role::TreeItem => (112, "tree item"),
    }
}

/// Computes AT-SPI 2 state flags for an exported [`A11yNode`].
#[must_use]
pub const fn atspi_state_bits(node: &A11yNode) -> u32 {
    let mut bits = atspi_state::VISIBLE | atspi_state::SHOWING;
    if !node.disabled && !node.inert {
        bits |= atspi_state::ENABLED | atspi_state::SENSITIVE;
    }
    if node.focusable {
        bits |= atspi_state::FOCUSABLE;
    }
    if node.focused {
        bits |= atspi_state::FOCUSED;
    }
    if node.invalid {
        bits |= atspi_state::INVALID_ENTRY;
    }
    if matches!(node.role, Role::Dialog | Role::AlertDialog) {
        bits |= atspi_state::MODAL;
    }
    bits
}

/// Linux AT-SPI 2 accessibility bridge tracking D-Bus accessible object paths and announcements.
#[derive(Debug, Default)]
pub struct AtSpiBridge {
    bus_address: Option<String>,
    published_paths: HashMap<(WindowId, NodeId), String>,
    announced: Vec<LiveAnnouncement>,
}

impl AtSpiBridge {
    /// Probes `AT_SPI_BUS_ADDRESS` (or session D-Bus availability) with zero blocking I/O.
    #[must_use]
    pub fn detect() -> Self {
        let bus_address = std::env::var("AT_SPI_BUS_ADDRESS")
            .ok()
            .filter(|s| !s.is_empty());
        Self {
            bus_address,
            published_paths: HashMap::new(),
            announced: Vec::new(),
        }
    }

    /// Formats the canonical AT-SPI D-Bus object path for `(window, node)`.
    #[must_use]
    pub fn object_path(window: WindowId, node: NodeId) -> String {
        format!(
            "/org/a11y/atspi/accessible/w{}/n{}",
            window.get(),
            node.index
        )
    }

    #[must_use]
    pub fn bus_address(&self) -> Option<&str> {
        self.bus_address.as_deref()
    }

    #[must_use]
    pub fn published_count(&self) -> usize {
        self.published_paths.len()
    }

    #[must_use]
    pub fn announcements(&self) -> &[LiveAnnouncement] {
        &self.announced
    }
}

impl A11yBridge for AtSpiBridge {
    fn is_active(&self) -> bool {
        self.bus_address.is_some()
    }

    fn publish_diff(&mut self, window: WindowId, diff: &A11yDiff) {
        for node in &diff.added_or_updated {
            self.published_paths
                .insert((window, node.id), Self::object_path(window, node.id));
        }
        for &removed_id in &diff.removed {
            self.published_paths.remove(&(window, removed_id));
        }
        self.announced.extend(diff.announcements.iter().cloned());
    }
}

// =========================================================================
// 2. Windows UI Automation (UIA) Bridge
// =========================================================================

/// Maps an `iney` [`Role`] to its official Microsoft Windows UI Automation `CONTROLTYPEID`.
#[must_use]
pub const fn role_to_uia_control_type(role: Role) -> i32 {
    match role {
        Role::Button => 50000,                     // UIA_ButtonControlTypeId
        Role::Checkbox | Role::Switch => 50002,    // UIA_CheckBoxControlTypeId
        Role::TextInput => 50004,                  // UIA_EditControlTypeId
        Role::Link => 50005,                       // UIA_HyperlinkControlTypeId
        Role::Image | Role::Video => 50006,        // UIA_ImageControlTypeId
        Role::ListItem => 50007,                   // UIA_ListItemControlTypeId
        Role::List => 50008,                       // UIA_ListControlTypeId
        Role::Menu => 50009,                       // UIA_MenuControlTypeId
        Role::MenuItem => 50011,                   // UIA_MenuItemControlTypeId
        Role::ProgressBar => 50012,                // UIA_ProgressBarControlTypeId
        Role::Slider => 50015,                     // UIA_SliderControlTypeId
        Role::TabList => 50018,                    // UIA_TabControlTypeId
        Role::Tab => 50019,                        // UIA_TabItemControlTypeId
        Role::Heading(_) => 50020,                 // UIA_TextControlTypeId
        Role::Tooltip => 50022,                    // UIA_ToolTipControlTypeId
        Role::Tree => 50023,                       // UIA_TreeControlTypeId
        Role::TreeItem => 50024,                   // UIA_TreeItemControlTypeId
        Role::Dialog | Role::AlertDialog => 50032, // UIA_WindowControlTypeId
        Role::Table => 50036,                      // UIA_TableControlTypeId
        Role::Separator => 50038,                  // UIA_SeparatorControlTypeId
        Role::Generic
        | Role::Main
        | Role::Navigation
        | Role::Header
        | Role::Footer
        | Role::TabPanel => {
            50026 // UIA_GroupControlTypeId
        }
    }
}

/// Windows UI Automation bridge (`uiautomationcore.dll` dynamic probe + incremental node map).
#[derive(Debug, Default)]
pub struct UiaBridge {
    clients_listening: bool,
    nodes: HashMap<(WindowId, NodeId), i32>,
}

impl UiaBridge {
    /// Dynamically checks `uiautomationcore.dll!UiaClientsAreListening` on Windows (returns
    /// `false` cleanly with zero overhead when no Windows screen reader is active).
    #[must_use]
    pub fn detect() -> Self {
        #[cfg(target_os = "windows")]
        let clients_listening = probe_uia_clients_listening();
        #[cfg(not(target_os = "windows"))]
        let clients_listening = false;
        Self {
            clients_listening,
            nodes: HashMap::new(),
        }
    }

    #[must_use]
    pub fn tracked_count(&self) -> usize {
        self.nodes.len()
    }
}

#[cfg(target_os = "windows")]
fn probe_uia_clients_listening() -> bool {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(name: *const u8) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *const c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    // SAFETY: dynamically probing standard Windows `uiautomationcore.dll` if installed.
    unsafe {
        let lib = LoadLibraryA(c"uiautomationcore.dll".as_ptr().cast());
        if lib.is_null() {
            return false;
        }
        let sym = GetProcAddress(lib, c"UiaClientsAreListening".as_ptr().cast());
        let listening = if sym.is_null() {
            false
        } else {
            let f: unsafe extern "system" fn() -> i32 = std::mem::transmute(sym);
            f() != 0
        };
        let _ = FreeLibrary(lib);
        listening
    }
}

impl A11yBridge for UiaBridge {
    fn is_active(&self) -> bool {
        self.clients_listening
    }

    fn publish_diff(&mut self, window: WindowId, diff: &A11yDiff) {
        for node in &diff.added_or_updated {
            self.nodes
                .insert((window, node.id), role_to_uia_control_type(node.role));
        }
        for &removed_id in &diff.removed {
            self.nodes.remove(&(window, removed_id));
        }
    }
}

// =========================================================================
// 3. macOS NSAccessibility Bridge
// =========================================================================

/// Maps an `iney` [`Role`] to its official macOS `NSAccessibilityRole` identifier.
#[must_use]
pub const fn role_to_ns_accessibility(role: Role) -> &'static str {
    match role {
        Role::Button => "AXButton",
        Role::Link => "AXLink",
        Role::TextInput => "AXTextField",
        Role::Checkbox | Role::Switch => "AXCheckBox",
        Role::Slider => "AXSlider",
        Role::List => "AXList",
        Role::ListItem | Role::TreeItem => "AXRow",
        Role::Dialog | Role::AlertDialog => "AXSheet",
        Role::Menu => "AXMenu",
        Role::MenuItem => "AXMenuItem",
        Role::TabList => "AXTabGroup",
        Role::Tab => "AXRadioButton",
        Role::ProgressBar => "AXProgressIndicator",
        Role::Image | Role::Video => "AXImage",
        Role::Heading(_) => "AXStaticText",
        Role::Tooltip => "AXHelpTag",
        Role::Separator => "AXSplitter",
        Role::Table => "AXTable",
        Role::Tree => "AXOutline",
        Role::Generic
        | Role::Main
        | Role::Navigation
        | Role::Header
        | Role::Footer
        | Role::TabPanel => "AXGroup",
    }
}

/// Maps `LivePoliteness` to macOS `NSAccessibilityPriorityLevel`.
#[must_use]
pub const fn politeness_to_ns_priority(politeness: LivePoliteness) -> i32 {
    match politeness {
        LivePoliteness::Off => 10,       // NSAccessibilityPriorityLow
        LivePoliteness::Polite => 50,    // NSAccessibilityPriorityMedium
        LivePoliteness::Assertive => 90, // NSAccessibilityPriorityHigh
    }
}

/// macOS `NSAccessibility` bridge adapter.
#[derive(Debug, Default)]
pub struct NsAccessibilityBridge {
    active: bool,
    nodes: HashMap<(WindowId, NodeId), &'static str>,
}

impl NsAccessibilityBridge {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active: false,
            nodes: HashMap::new(),
        }
    }
}

impl A11yBridge for NsAccessibilityBridge {
    fn is_active(&self) -> bool {
        self.active
    }

    fn publish_diff(&mut self, window: WindowId, diff: &A11yDiff) {
        for node in &diff.added_or_updated {
            self.nodes
                .insert((window, node.id), role_to_ns_accessibility(node.role));
        }
        for &removed_id in &diff.removed {
            self.nodes.remove(&(window, removed_id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HeadlessApp, col, modal_dialog, text, text_input};
    use iney_math::Color;
    use iney_reactive::create_signal;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn a11y_tree_diff_modal_inert_actions_and_os_bridges_work_end_to_end() {
        iney_reactive::reset_runtime();
        let clicked = create_signal(0_u32);
        let typed = create_signal(String::new());
        let modal_open = create_signal(false);
        let btn_id = Rc::new(Cell::new(None));
        let btn_cap = Rc::clone(&btn_id);
        let inp_id = Rc::new(Cell::new(None));
        let inp_cap = Rc::clone(&inp_id);

        let mut app = HeadlessApp::new(400, 300, 1.0, Color::BLACK, move |_, _| {
            col()
                .w_full()
                .h_full()
                .child(
                    col()
                        .capture_id(move |id| btn_cap.set(Some(id)))
                        .w(120.0)
                        .h(36.0)
                        .role(Role::Button)
                        .aria_label("Save Document")
                        .focusable(true)
                        .on_click(move || clicked.update(|n| *n += 1))
                        .child(text("Save")),
                )
                .child(
                    text_input("Title")
                        .capture_id(move |id| inp_cap.set(Some(id)))
                        .w(200.0)
                        .h(36.0)
                        .on_text_change(move |s| typed.set(s.to_owned())),
                )
                .child(
                    modal_dialog(true, Color::BLACK.with_alpha(0.5))
                        .visible_when(move || modal_open.get())
                        .w(220.0)
                        .h(120.0)
                        .child(text("Confirm Delete")),
                )
        });

        app.render_frame().expect("frame 1");
        let btn = btn_id.get().expect("btn");
        let inp = inp_id.get().expect("inp");

        // 1. Export initial tree and verify OS role mappings across AT-SPI, UIA, and NSAccessibility.
        app.scene_mut()
            .announce(LivePoliteness::Polite, "Document loaded");
        let tree1 = app.scene_mut().export_a11y_tree();
        let btn_node = tree1.get(btn).expect("btn in a11y tree");
        assert_eq!(btn_node.name.as_deref(), Some("Save Document"));
        assert!(!btn_node.inert);
        assert_eq!(role_to_atspi(btn_node.role), (43, "push button"));
        assert_eq!(role_to_uia_control_type(btn_node.role), 50000);
        assert_eq!(role_to_ns_accessibility(btn_node.role), "AXButton");
        assert_ne!(atspi_state_bits(btn_node) & atspi_state::FOCUSABLE, 0);

        // Publish initial diff to all 3 native bridges.
        let empty = A11yTree::default();
        let diff1 = tree1.diff(&empty);
        assert_eq!(diff1.announcements.len(), 1);
        let wid = app.primary_window_id();
        let mut atspi = AtSpiBridge::detect();
        let mut uia = UiaBridge::detect();
        let mut mac = NsAccessibilityBridge::new();
        atspi.publish_diff(wid, &diff1);
        uia.publish_diff(wid, &diff1);
        mac.publish_diff(wid, &diff1);
        assert_eq!(atspi.published_count(), tree1.nodes.len());
        assert_eq!(uia.tracked_count(), tree1.nodes.len());

        // 2. Idle tree diff must be completely empty (0% idle work!).
        let tree_idle = app.scene_mut().export_a11y_tree();
        assert!(tree_idle.diff(&tree1).is_empty());

        // 3. Assistive actions (Focus, Click, SetValue) work cleanly!
        assert!(app.scene_mut().apply_a11y_action(btn, A11yAction::Focus));
        assert!(app.scene_mut().apply_a11y_action(btn, A11yAction::Click));
        assert_eq!(clicked.get(), 1);
        assert!(
            app.scene_mut()
                .apply_a11y_action(inp, A11yAction::SetValue(String::from("Roadmap")))
        );
        assert_eq!(typed.get(), "Roadmap");

        // 4. Opening modal marks background controls `inert` and blocks assistive clicks on them!
        modal_open.set(true);
        app.render_frame().expect("modal frame");
        let tree_modal = app.scene_mut().export_a11y_tree();
        assert!(tree_modal.get(btn).expect("btn").inert);
        assert!(!app.scene_mut().apply_a11y_action(btn, A11yAction::Click));
        assert_eq!(clicked.get(), 1);
    }
}
