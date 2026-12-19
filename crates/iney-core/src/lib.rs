//! Core UI framework: flat arena scene graph, fluent builder API, layout engine,
//! top-layer + anchor positioning, `VirtualList`, focus/gestures, motion, and A11y semantics.

use iney_math::Size;

/// Generational node handle inside the flat scene arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeId {
    pub index: u32,
    pub generation: u32,
}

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
}

/// Live-region politeness for assistive technology announcements.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum LivePoliteness {
    #[default]
    Off,
    Polite,
    Assertive,
}
