//! Core UI framework: flat arena scene graph, fluent builder API, layout engine,
//! top-layer + anchor positioning, `VirtualList`, focus/gestures, motion, and A11y semantics.

pub mod app;
pub mod builder;
pub mod motion;
pub mod scene;
pub mod style;
pub mod virtual_list;

use iney_math::Size;

pub use app::{HeadlessApp, PerfTelemetry, current_rss_mb};
pub use builder::{
    View, col, grid, image_canvas, modal_dialog, popover, row, scroll_y, stack, text, text_input,
    text_reactive, virtual_list,
};
pub use motion::{ReducedMotionBehavior, SpringConfig, SpringValue};
pub use scene::{
    ImageFrame, LiveAnnouncement, NodePatch, PatchQueue, Scene, WindowCommand, WindowCommandQueue,
};
pub use style::{
    Align, AnchorPlacement, BackdropBlurStyle, DisplayMode, GridTrack, Justify, Length, Overflow,
    OverlayKind, ScrollDirection, ShadowStyle, Style,
};
pub use virtual_list::VirtualListState;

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

#[cfg(test)]
mod tests {
    use super::*;
    use iney_math::{Color, Point};
    use iney_platform::{Key, Modifiers};
    use iney_reactive::{create_signal, reset_runtime};
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn reactive_counter_modal_inert_and_100k_virtual_list_end_to_end() {
        reset_runtime();
        let count = create_signal(0_u32);
        let modal_open = create_signal(false);
        let submitted = Rc::new(std::cell::RefCell::new(String::new()));
        let submitted_ref = Rc::clone(&submitted);
        let btn_id = Rc::new(Cell::new(None));
        let btn_id_cap = Rc::clone(&btn_id);
        let input_id = Rc::new(Cell::new(None));
        let input_id_cap = Rc::clone(&input_id);

        let mut app = HeadlessApp::new(800, 600, 1.0, Color::from_hex(0x0010_141E), move |_, _| {
            col()
                .w_full()
                .h_full()
                .p(16.0)
                .gap(12.0)
                .child(
                    row()
                        .gap(8.0)
                        .child(
                            col()
                                .capture_id(move |id| btn_id_cap.set(Some(id)))
                                .px(14.0)
                                .py(8.0)
                                .rounded(8.0)
                                .bg(Color::oklch(0.55, 0.18, 255.0))
                                .on_click(move || count.update(|c| *c += 1))
                                .child(text_reactive(move || format!("Clicks: {}", count.get()))),
                        )
                        .child(
                            text_input("Type message...")
                                .capture_id(move |id| input_id_cap.set(Some(id)))
                                .flex_grow(1.0)
                                .px(10.0)
                                .py(8.0)
                                .rounded(8.0)
                                .bg(Color::oklch(0.22, 0.01, 255.0))
                                .on_submit(move |val| {
                                    *submitted_ref.borrow_mut() = val.to_owned();
                                }),
                        ),
                )
                .child(
                    virtual_list(100_000, 48.0, true, |idx| {
                        row()
                            .p(8.0)
                            .rounded(8.0)
                            .bg(Color::oklch(0.20, 0.01, 255.0))
                            .child(text(format!("Message #{idx}")))
                    })
                    .flex_grow(1.0)
                    .w_full(),
                )
                .child(
                    modal_dialog(true, Color::BLACK.with_alpha(0.5))
                        .visible_when(move || modal_open.get())
                        .on_dismiss(move || modal_open.set(false))
                        .w(300.0)
                        .p(20.0)
                        .rounded(12.0)
                        .bg(Color::oklch(0.25, 0.02, 255.0))
                        .child(text("Modal Dialog")),
                )
        });

        let stats = app.render_frame().expect("first frame");
        assert!(stats.instances > 10);
        // 100,000 virtual items must materialize only O(visible) nodes!
        assert!(
            app.scene().live_node_count() < 120,
            "expected O(visible) nodes, got {}",
            app.scene().live_node_count()
        );

        // Click button -> signal increments.
        let btn_rect = app
            .scene()
            .node(btn_id.get().expect("btn"))
            .expect("btn node")
            .computed_rect;
        app.click(btn_rect.center());
        assert_eq!(count.get(), 1);

        // Open modal -> clicking underlying button is blocked by `inert` & light-dismiss closes modal!
        modal_open.set(true);
        app.render_frame().expect("modal frame");
        assert!(app.scene().active_modal().is_some());
        app.click(btn_rect.center());
        assert_eq!(
            count.get(),
            1,
            "background button must be inert behind modal"
        );
        assert!(!modal_open.get(), "outside click must light-dismiss modal");

        // Focus text input, type Cyrillic + Latin, and press Enter.
        let inp_rect = app
            .scene()
            .node(input_id.get().expect("input"))
            .expect("input node")
            .computed_rect;
        app.render_frame().expect("post-modal frame");
        app.click(inp_rect.center());
        app.type_text("Привет iney");
        app.press_key(Key::Enter, Modifiers::default(), None);
        assert_eq!(submitted.borrow().as_str(), "Привет iney");
    }

    #[test]
    fn anchor_popover_flips_inside_viewport() {
        reset_runtime();
        let pop_id = Rc::new(Cell::new(None));
        let pop_cap = Rc::clone(&pop_id);
        let pt = create_signal(Point::new(780.0, 580.0)); // near bottom-right corner!

        let mut app = HeadlessApp::new(800, 600, 1.0, Color::BLACK, move |_, _| {
            col().w_full().h_full().child(
                popover(None, AnchorPlacement::BottomStart, 4.0, true)
                    .capture_id(move |id| pop_cap.set(Some(id)))
                    .bind_anchor_point(pt)
                    .w(180.0)
                    .h(120.0)
                    .bg(Color::WHITE),
            )
        });

        app.render_frame().expect("render");
        let rect = app
            .scene()
            .node(pop_id.get().expect("pop"))
            .expect("pop node")
            .computed_rect;
        assert!(
            rect.right() <= 800.0,
            "popover overflowed right edge: {rect:?}"
        );
        assert!(
            rect.bottom() <= 600.0,
            "popover overflowed bottom edge: {rect:?}"
        );
        assert!(rect.left() >= 0.0 && rect.top() >= 0.0);
    }
}
