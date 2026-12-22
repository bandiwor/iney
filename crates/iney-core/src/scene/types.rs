//! Core scene metadata, interaction state, event payloads, callbacks, and window commands.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use iney_math::{Point, Rect, Size};
use iney_platform::{ImeEvent, Key, Modifiers};

use crate::style::{ScrollDirection, Style};
use crate::{LivePoliteness, NodeId, Role};

/// Bitflags tracking which pipeline phases need work for a node.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DirtyFlags(u8);

impl DirtyFlags {
    pub const NONE: Self = Self(0);
    pub const LAYOUT: Self = Self(1 << 0);
    pub const PAINT: Self = Self(1 << 1);
    pub const TEXT: Self = Self(1 << 2);
    pub const ALL: Self = Self(0b111);

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

const SEM_FOCUSABLE: u8 = 1 << 0;
const SEM_DISABLED: u8 = 1 << 1;
const SEM_INVALID: u8 = 1 << 2;
const SEM_INERT: u8 = 1 << 3;
const SEM_AUTOFOCUS: u8 = 1 << 4;

/// Cold accessibility strings allocated only for nodes with explicit `aria_label`/`aria_description`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct A11yText {
    pub label: Option<String>,
    pub description: Option<String>,
}

/// Compact 16-byte accessibility metadata per node (down from 56 B).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Semantics {
    pub text: Option<Box<A11yText>>,
    pub role: Role,
    pub live: LivePoliteness,
    flags: u8,
}

impl Semantics {
    #[inline]
    pub const fn focusable(&self) -> bool {
        (self.flags & SEM_FOCUSABLE) != 0
    }

    #[inline]
    pub fn set_focusable(&mut self, v: bool) {
        if v {
            self.flags |= SEM_FOCUSABLE;
        } else {
            self.flags &= !SEM_FOCUSABLE;
        }
    }

    #[inline]
    pub const fn disabled(&self) -> bool {
        (self.flags & SEM_DISABLED) != 0
    }

    #[inline]
    pub fn set_disabled(&mut self, v: bool) {
        if v {
            self.flags |= SEM_DISABLED;
        } else {
            self.flags &= !SEM_DISABLED;
        }
    }

    #[inline]
    pub const fn invalid(&self) -> bool {
        (self.flags & SEM_INVALID) != 0
    }

    #[inline]
    pub fn set_invalid(&mut self, v: bool) {
        if v {
            self.flags |= SEM_INVALID;
        } else {
            self.flags &= !SEM_INVALID;
        }
    }

    #[inline]
    pub const fn inert(&self) -> bool {
        (self.flags & SEM_INERT) != 0
    }

    #[inline]
    pub fn set_inert(&mut self, v: bool) {
        if v {
            self.flags |= SEM_INERT;
        } else {
            self.flags &= !SEM_INERT;
        }
    }

    #[inline]
    pub const fn autofocus(&self) -> bool {
        (self.flags & SEM_AUTOFOCUS) != 0
    }

    #[inline]
    pub fn set_autofocus(&mut self, v: bool) {
        if v {
            self.flags |= SEM_AUTOFOCUS;
        } else {
            self.flags &= !SEM_AUTOFOCUS;
        }
    }

    #[inline]
    pub fn label(&self) -> Option<&str> {
        self.text.as_deref().and_then(|t| t.label.as_deref())
    }

    #[inline]
    pub fn set_label(&mut self, label: Option<String>) {
        if label.is_none() && self.text.is_none() {
            return;
        }
        self.text.get_or_insert_with(Box::default).label = label;
    }

    #[inline]
    pub fn description(&self) -> Option<&str> {
        self.text.as_deref().and_then(|t| t.description.as_deref())
    }

    #[inline]
    pub fn set_description(&mut self, desc: Option<String>) {
        if desc.is_none() && self.text.is_none() {
            return;
        }
        self.text.get_or_insert_with(Box::default).description = desc;
    }
}

const INT_HOVERED: u8 = 1 << 0;
const INT_PRESSED: u8 = 1 << 1;
const INT_FOCUSED: u8 = 1 << 2;
const INT_FOCUS_VISIBLE: u8 = 1 << 3;
const INT_DROP_HOVERED: u8 = 1 << 4;

/// Compact 1-byte bitfield of live interaction flags (down from 4 B).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InteractionState(u8);

impl InteractionState {
    #[inline]
    pub const fn hovered(self) -> bool {
        (self.0 & INT_HOVERED) != 0
    }

    #[inline]
    pub fn set_hovered(&mut self, v: bool) {
        if v {
            self.0 |= INT_HOVERED;
        } else {
            self.0 &= !INT_HOVERED;
        }
    }

    #[inline]
    pub const fn pressed(self) -> bool {
        (self.0 & INT_PRESSED) != 0
    }

    #[inline]
    pub fn set_pressed(&mut self, v: bool) {
        if v {
            self.0 |= INT_PRESSED;
        } else {
            self.0 &= !INT_PRESSED;
        }
    }

    #[inline]
    pub const fn focused(self) -> bool {
        (self.0 & INT_FOCUSED) != 0
    }

    #[inline]
    pub fn set_focused(&mut self, v: bool) {
        if v {
            self.0 |= INT_FOCUSED;
        } else {
            self.0 &= !INT_FOCUSED;
        }
    }

    #[inline]
    pub const fn focus_visible(self) -> bool {
        (self.0 & INT_FOCUS_VISIBLE) != 0
    }

    #[inline]
    pub fn set_focus_visible(&mut self, v: bool) {
        if v {
            self.0 |= INT_FOCUS_VISIBLE;
        } else {
            self.0 &= !INT_FOCUS_VISIBLE;
        }
    }

    #[inline]
    pub const fn drop_hovered(self) -> bool {
        (self.0 & INT_DROP_HOVERED) != 0
    }

    #[inline]
    pub fn set_drop_hovered(&mut self, v: bool) {
        if v {
            self.0 |= INT_DROP_HOVERED;
        } else {
            self.0 &= !INT_DROP_HOVERED;
        }
    }
}

/// Typed drag-and-drop payload carried during an internal UI drag operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DragPayload {
    /// Semantic MIME/domain tag matched against drop targets (e.g. `"kanban/card"`, `"tree/item"`).
    pub kind: String,
    /// Application-defined item identifier or serialized value.
    pub data: String,
    /// Human-readable preview label rendered in the floating cursor drag ghost.
    pub label: String,
}

impl DragPayload {
    pub fn new(kind: impl Into<String>, data: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            data: data.into(),
            label: label.into(),
        }
    }
}

/// Rich keyboard input event delivered to [`crate::View::on_key_event`] handlers (including
/// OS-composed UTF-8 text and synchronous clipboard paste payloads for custom editors).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    pub key: Key,
    pub modifiers: Modifiers,
    pub text: Option<&'a str>,
    pub clipboard_in: Option<&'a str>,
}

/// Mutable side-effect context passed alongside [`KeyEvent`] so custom editable widgets (such as
/// code editors or terminals) can write directly to the OS clipboard without touching `Scene`.
#[derive(Debug, Default)]
pub struct KeyContext {
    pending_clipboard: Option<String>,
}

impl KeyContext {
    #[inline]
    pub fn set_clipboard(&mut self, text: impl Into<String>) {
        self.pending_clipboard = Some(text.into());
    }

    #[inline]
    pub(super) fn take_clipboard(&mut self) -> Option<String> {
        self.pending_clipboard.take()
    }
}

/// Rich pointer-down event delivered to [`crate::View::on_pointer_event`] handlers,
/// carrying cursor position, target bounds, live modifiers, and single/double/triple click count.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerDownEvent {
    pub pos: Point,
    pub rect: Rect,
    pub modifiers: Modifiers,
    /// Consecutive click count (`1` = single, `2` = double, `3` = triple) within 400ms / 8px.
    pub click_count: u8,
}

/// Mouse-wheel / trackpad scroll event carrying live keyboard [`Modifiers`] (enabling `Ctrl+Scroll`
/// zoom alongside regular scrolling).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WheelEvent {
    pub delta_x: f32,
    pub delta_y: f32,
    pub modifiers: Modifiers,
}

/// Callback signatures stored on interactive nodes (cloned out before invoking to prevent re-entrancy).
pub type ClickCallback = Rc<dyn Fn()>;
pub type HoverCallback = Rc<dyn Fn(bool)>;
pub type FocusCallback = Rc<dyn Fn(bool)>;
pub type WheelCallback = Rc<dyn Fn(WheelEvent) -> bool>;
pub type PointCallback = Rc<dyn Fn(Point)>;
pub type PointerRectCallback = Rc<dyn Fn(Point, Rect)>;
pub type PointerModsCallback = Rc<dyn Fn(Point, Rect, Modifiers)>;
pub type PointerDownEventCallback = Rc<dyn Fn(PointerDownEvent)>;
pub type TextCallback = Rc<dyn Fn(&str)>;
pub type KeyCallback = Rc<dyn Fn(Key, Modifiers) -> bool>;
pub type KeyEventCallback = Rc<dyn Fn(&KeyEvent<'_>, &mut KeyContext) -> bool>;
pub type PasteCallback = Rc<dyn Fn(&str) -> bool>;
pub type ImeCallback = Rc<dyn Fn(&ImeEvent)>;
pub type ScrollStateCallback = Rc<dyn Fn(ScrollDirection, f32)>;
pub type ContainerStyleFn = Rc<dyn Fn(f32, &mut Style)>;
pub type LayoutSizeCallback = Rc<dyn Fn(Size)>;
pub type VirtualItemBuilder = Rc<dyn Fn(usize) -> crate::builder::View>;
pub type DragPayloadFn = Rc<dyn Fn() -> DragPayload>;
pub type DropCallback = Rc<dyn Fn(&DragPayload, Point, Rect)>;
pub type FileDropCallback = Rc<dyn Fn(&[PathBuf], Point)>;

/// Cross-platform window management actions emitted by CSD chrome (e.g. `iney-ui::Titlebar`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
    StartDrag,
    StartResize(u32),
}

/// Shared single-thread queue for CSD window commands drained by the platform runner.
#[derive(Default, Clone)]
pub struct WindowCommandQueue {
    inner: Rc<RefCell<Vec<WindowCommand>>>,
}

impl std::fmt::Debug for WindowCommandQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowCommandQueue")
            .field("pending", &self.inner.borrow().len())
            .finish()
    }
}

impl WindowCommandQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&self, cmd: WindowCommand) {
        self.inner.borrow_mut().push(cmd);
    }

    pub fn drain(&self) -> Vec<WindowCommand> {
        std::mem::take(&mut *self.inner.borrow_mut())
    }
}

/// Live-region screen-reader announcement emitted by `Scene`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveAnnouncement {
    pub politeness: LivePoliteness,
    pub message: String,
}

/// Live internal UI drag-and-drop session state.
#[derive(Debug, Clone)]
pub(super) struct ActiveUiDrag {
    pub source: NodeId,
    pub payload: DragPayload,
    pub pos: Point,
    pub hovered_target: Option<NodeId>,
}

/// Active primary touch contact tracked across `Started -> Moved -> Ended/Cancelled`.
#[derive(Debug, Clone, Copy)]
pub(super) struct ActiveTouch {
    pub id: i32,
    pub start_pos: Point,
    pub last_pos: Point,
    pub scrolling: bool,
}
