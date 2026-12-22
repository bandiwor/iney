//! Core UI framework: flat arena scene graph, fluent builder API, layout engine,
//! top-layer + anchor positioning, `VirtualList`, focus/gestures, motion, and A11y semantics.

pub mod a11y;
pub mod app;
pub mod builder;
#[cfg(feature = "devtools")]
pub mod devtools;
pub mod dock;
pub mod headless;
pub mod motion;
pub mod scene;
pub mod style;
pub mod virtual_list;

#[cfg(test)]
mod tests;

use std::num::NonZeroU32;

use iney_math::Size;

pub use a11y::{
    A11yAction, A11yBridge, A11yDiff, A11yNode, A11yTree, AtSpiBridge, NsAccessibilityBridge,
    UiaBridge, atspi_state_bits, politeness_to_ns_priority, role_to_atspi,
    role_to_ns_accessibility, role_to_uia_control_type,
};
pub use app::{
    App, HeadlessApp, PerfTelemetry, WindowHandle, WindowManager, WindowOpenRequest, current_rss_mb,
};
pub use builder::{
    Component, FocusHandle, IntoReactive, View, canvas, col, context_provider, dynamic_view,
    dynamic_view_eq, grid, image_canvas, modal_dialog, popover, render_component, rich_text, row,
    scoped_view, scroll_x, scroll_y, stack, text, text_input, text_reactive, virtual_list,
};
#[cfg(feature = "devtools")]
pub use devtools::{FrameTimingRing, InspectorNodeSummary, SceneInspection, devtools_overlay};
pub use dock::{DockNode, DockTab, DockTree, DropZone, PaneId, SplitAxis, SplitId};
pub use headless::{
    Disclosure, FieldValidation, NavOrientation, RovingAction, RovingNav, SelectionKind,
    SelectionState,
};
pub use iney_render::{Brush, LineCap, LinearGradient, StrokeStyle, VectorPath};
pub use motion::{
    ReducedMotionBehavior, SpringConfig, SpringValue, has_active_animations, reset_animations,
    tick_animations, use_animation_loop, use_entry_spring, use_spring, use_spring_snappable,
    use_spring_with_reduced_motion,
};
pub use scene::{
    CanvasCallback, CanvasContext, DragPayload, ImageFrame, KeyContext, KeyEvent, LiveAnnouncement,
    NodePatch, PatchQueue, PointerDownEvent, Scene, WheelEvent, WindowCommand, WindowCommandQueue,
};
pub use style::{
    Align, AnchorPlacement, BackdropBlurStyle, DisplayMode, GridTrack, Justify, Length, Overflow,
    OverlayKind, ScrollDirection, ShadowStyle, Style,
};
pub use virtual_list::VirtualListState;

/// Generational node handle inside the flat scene arena (`Option<NodeId>` is 8 bytes via niche).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId {
    pub index: u32,
    pub generation: NonZeroU32,
}

#[inline]
pub(crate) const fn next_generation(g: NonZeroU32) -> NonZeroU32 {
    match g.checked_add(1) {
        Some(next) => next,
        None => NonZeroU32::MIN,
    }
}

const _: () = {
    assert!(size_of::<NodeId>() == 8);
    assert!(size_of::<Option<NodeId>>() == 8);
};

/// Constraints passed top-down during single-pass layout (`Constraints -> Size`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoxConstraints {
    pub min: Size,
    pub max: Size,
}

impl BoxConstraints {
    pub const UNBOUNDED: Self = Self {
        min: Size::ZERO,
        max: Size::INFINITY,
    };

    #[inline]
    pub const fn tight(size: Size) -> Self {
        Self {
            min: size,
            max: size,
        }
    }

    #[inline]
    pub const fn loose(max: Size) -> Self {
        Self {
            min: Size::ZERO,
            max,
        }
    }

    #[inline]
    pub fn constrain(self, size: Size) -> Size {
        size.clamp(self.min, self.max)
    }
}

/// Semantic accessibility role (bridges cleanly to AT-SPI / AccessKit / Android Accessibility).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Role {
    #[default]
    Generic,
    Main,
    Navigation,
    Header,
    Footer,
    Heading(u8),
    Button,
    Link,
    TextInput,
    Checkbox,
    Switch,
    Slider,
    List,
    ListItem,
    Dialog,
    AlertDialog,
    Menu,
    MenuItem,
    TabList,
    Tab,
    TabPanel,
    Tooltip,
    ProgressBar,
    Image,
    Video,
    Separator,
    Table,
    Tree,
    TreeItem,
}

/// Live-region politeness for assistive technology announcements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LivePoliteness {
    #[default]
    Off,
    Polite,
    Assertive,
}
