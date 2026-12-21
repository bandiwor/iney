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
            PaneId::FIRST,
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

#[test]
fn dock_json_roundtrips_control_chars_and_unicode_escapes() {
    let dock = DockTree::single_pane(vec![DockTab::new("tab\x00\x1b", "Term\x08\x0c\n\r\t\"\\/")]);
    let json = dock.to_json();
    let restored = DockTree::from_json(&json).expect("control-char JSON round-trip");
    assert_eq!(restored, dock);

    // Standard RFC 8259 escapes (`\b`, `\f`, `\/`, `\uXXXX`, UTF-16 surrogate pair) decode cleanly.
    let external = r#"{"next_pane_id":1,"next_split_id":1,"root":{"type":"tabs","id":3,"active":0,"tabs":[{"id":"x","title":"A\/B\b\f\u0043\uD83D\uDE00","closable":true}]}}"#;
    let parsed = DockTree::from_json(external).expect("parse standard JSON escapes");
    assert_eq!(
        parsed
            .active_tab_in(PaneId::new(3).expect("pane 3"))
            .map(|t| t.title.as_str()),
        Some("A/B\x08\x0cC😀")
    );
    // Stale `next_pane_id: 1` is bumped above existing PaneId(3) to prevent duplicate IDs.
    assert!(parsed.next_pane_id > 3);

    // Zero pane IDs are rejected cleanly (PaneId is NonZeroU32).
    let zero_id = r#"{"next_pane_id":2,"next_split_id":1,"root":{"type":"tabs","id":0,"active":0,"tabs":[]}}"#;
    assert!(DockTree::from_json(zero_id).is_err());

    // Unpaired surrogates are rejected cleanly without panicking.
    let bad = r#"{"next_pane_id":2,"next_split_id":1,"root":{"type":"tabs","id":1,"active":0,"tabs":[{"id":"x","title":"\uD83D","closable":true}]}}"#;
    assert!(DockTree::from_json(bad).is_err());
}

#[test]
fn dock_move_tab_invalid_target_preserves_tab_and_close_keeps_active_tab() {
    let mut dock = DockTree::single_pane(vec![
        DockTab::new("a", "A"),
        DockTab::new("b", "B"),
        DockTab::new("c", "C"),
        DockTab::new("d", "D"),
    ]);

    // Invalid target pane must return false without dropping the tab.
    assert!(!dock.move_tab("a", PaneId::new(999).expect("pane 999"), DropZone::Center));
    assert_eq!(dock.tabs_in(PaneId::FIRST).len(), 4);

    // Closing an earlier tab preserves the currently active tab ("c").
    assert!(dock.set_active_tab(PaneId::FIRST, "c"));
    assert_eq!(
        dock.active_tab_in(PaneId::FIRST).map(|t| t.id.as_str()),
        Some("c")
    );
    assert!(dock.close_tab("a"));
    assert_eq!(
        dock.active_tab_in(PaneId::FIRST).map(|t| t.id.as_str()),
        Some("c")
    );
}
