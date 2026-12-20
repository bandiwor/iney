//! Unit, persistence-integration, and Headless UI tests for `iney-router`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::{
    GuardDecision, NavDirection, NavOutcome, RouteLocation, RoutePattern, Router, RouterSnapshot,
    TypedRoute, TypedRouter,
};

#[test]
fn route_pattern_matches_static_params_wildcards_query_and_deep_links() {
    let loc = RouteLocation::parse("iney://chat/42?tab=media&q=hello%20world#msg-9");
    assert_eq!(loc.path, "/chat/42");
    assert_eq!(loc.query.get("tab"), Some("media"));
    assert_eq!(loc.query.get("q"), Some("hello world"));
    assert_eq!(loc.hash.as_deref(), Some("msg-9"));

    let https_deep = RouteLocation::parse("https://app.iney.dev/video/abc123?t=95");
    assert_eq!(https_deep.path, "/video/abc123");
    assert_eq!(https_deep.query.get_parsed::<u32>("t"), Some(95));

    let pat_chat = RoutePattern::compile("/chat/:chat_id");
    let params = pat_chat.matches("/chat/42").expect("match chat");
    assert_eq!(params.get_parsed::<u64>("chat_id"), Some(42));
    assert!(pat_chat.matches("/chat/42/extra").is_none());

    let pat_files = RoutePattern::compile("/files/*path");
    let fparams = pat_files
        .matches("/files/docs/2026/report%20v2.pdf")
        .expect("match wildcard");
    assert_eq!(fparams.get("path"), Some("docs/2026/report v2.pdf"));

    // Roundtrip URI serialization.
    let rebuilt = RouteLocation::parse(&loc.to_uri_string());
    assert_eq!(rebuilt, loc);
}

#[test]
fn router_handles_specificity_history_guards_redirects_and_storage_snapshots() {
    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let authed = Arc::new(AtomicBool::new(false));
    let router = Router::new("/");
    router
        .route("home", "/")
        .route("chat_new", "/chat/new")
        .route("chat_detail", "/chat/:id")
        .route("admin", "/admin")
        .route("login", "/login")
        .fallback("not_found");

    // Auth guard redirects `/admin` -> `/login?next=%2Fadmin` when logged out!
    {
        let auth = Arc::clone(&authed);
        router.before_each(move |_from, to| {
            if to.path == "/admin" && !auth.load(Ordering::Relaxed) {
                GuardDecision::Redirect(
                    RouteLocation::new("/login").with_query("next", to.path.clone()),
                )
            } else {
                GuardDecision::Allow
            }
        });
    }

    // Specificity: static `/chat/new` beats dynamic `/chat/:id`!
    assert_eq!(
        router.push("/chat/new"),
        NavOutcome::Committed(RouteLocation::new("/chat/new"))
    );
    assert_eq!(router.current_match().expect("match").id, "chat_new");

    // Dynamic `/chat/99` extracts `:id = 99`.
    router.push("/chat/99");
    let m = router.current_match().expect("chat 99");
    assert_eq!(m.id, "chat_detail");
    assert_eq!(m.params.get_parsed::<u64>("id"), Some(99));
    assert!(router.is_prefix("/chat"));
    assert!(router.can_back());
    assert!(!router.can_forward());

    // Guard redirect when unauthenticated.
    router.push("/admin");
    assert_eq!(router.location().path, "/login");
    assert_eq!(router.location().query.get("next"), Some("/admin"));

    // Authenticate and push `/admin` cleanly.
    authed.store(true, Ordering::Relaxed);
    router.replace("/admin");
    assert_eq!(router.location().path, "/admin");
    assert_eq!(router.direction(), NavDirection::Replace);

    // Back / Forward stack navigation.
    router.back();
    assert_eq!(router.location().path, "/chat/99");
    assert_eq!(router.direction(), NavDirection::Back);
    assert!(router.can_forward());

    router.forward();
    assert_eq!(router.location().path, "/admin");
    assert_eq!(router.direction(), NavDirection::Forward);

    // Fallback route for unknown path.
    router.push("/does/not/exist");
    assert_eq!(router.current_match().expect("fallback").id, "not_found");

    // Persist router snapshot inside `iney-storage::KvStore` and restore into a brand new Router!
    let store = iney_storage::KvStore::in_memory();
    let snap = router.snapshot();
    store
        .set("nav.entries", &snap.entries)
        .expect("save entries");
    store.set("nav.index", &snap.index).expect("save index");

    let restored_snap = RouterSnapshot {
        entries: store.get("nav.entries").expect("load entries"),
        index: store.get("nav.index").expect("load index"),
    };
    let fresh_router = Router::new("/");
    fresh_router.restore(&restored_snap);
    assert_eq!(fresh_router.location().path, "/does/not/exist");
    assert!(fresh_router.can_back());
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppRoute {
    Home,
    Chat { id: u64, tab: Option<String> },
    Settings,
}

impl TypedRoute for AppRoute {
    fn to_location(&self) -> RouteLocation {
        match self {
            Self::Home => RouteLocation::new("/"),
            Self::Chat { id, tab } => {
                let mut loc = RouteLocation::new(format!("/chat/{id}"));
                if let Some(t) = tab {
                    loc = loc.with_query("tab", t.clone());
                }
                loc
            }
            Self::Settings => RouteLocation::new("/settings"),
        }
    }

    fn from_location(location: &RouteLocation) -> Option<Self> {
        if location.path == "/" {
            return Some(Self::Home);
        }
        if location.path == "/settings" {
            return Some(Self::Settings);
        }
        let pat = RoutePattern::compile("/chat/:id");
        let params = pat.matches(&location.path)?;
        let id = params.get_parsed::<u64>("id")?;
        let tab = location.query.get("tab").map(ToOwned::to_owned);
        Some(Self::Chat { id, tab })
    }
}

#[test]
fn typed_router_supports_enum_navigation_and_deep_links() {
    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let router = TypedRouter::new(AppRoute::Home);
    assert_eq!(router.current(), AppRoute::Home);

    router.open_url("iney://chat/777?tab=pinned");
    assert_eq!(
        router.current(),
        AppRoute::Chat {
            id: 777,
            tab: Some(String::from("pinned"))
        }
    );

    router.push(&AppRoute::Settings);
    assert_eq!(router.current(), AppRoute::Settings);
    router.back();
    assert_eq!(
        router.current(),
        AppRoute::Chat {
            id: 777,
            tab: Some(String::from("pinned"))
        }
    );
}

#[cfg(feature = "ui")]
#[test]
fn router_outlet_animates_transitions_and_swaps_visible_views_in_headless_app() {
    use iney_core::{HeadlessApp, Role, col, reset_animations, text};
    use iney_math::Color;
    use iney_reactive::reset_runtime;

    use crate::{TransitionKind, router_outlet};

    reset_runtime();
    reset_animations();

    let router = Router::new("/");
    router.route("home", "/").route("settings", "/settings");
    let r_nav = router.clone();

    let mut app = HeadlessApp::new(480, 240, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(router_outlet(
            &r_nav,
            TransitionKind::SlideFade,
            || false,
            vec![
                (
                    "home",
                    text("Home Screen")
                        .role(Role::Generic)
                        .aria_label("Home view"),
                ),
                (
                    "settings",
                    text("Settings Screen")
                        .role(Role::Generic)
                        .aria_label("Settings view"),
                ),
            ],
        ))
    });

    app.render_frame().expect("home frame");
    let is_visible_label = |app: &HeadlessApp, label: &str| {
        let scene = app.scene();
        let Some((mut cur, _)) = scene
            .iter_nodes()
            .find(|(_, n)| n.semantics.label() == Some(label))
        else {
            return false;
        };
        loop {
            let Some(node) = scene.node(cur) else {
                return false;
            };
            if !node.is_visible() {
                return false;
            }
            match node.parent {
                Some(p) => cur = p,
                None => return true,
            }
        }
    };
    assert!(is_visible_label(&app, "Home view"));
    assert!(!is_visible_label(&app, "Settings view"));

    // Navigate forward to `/settings` and step transition springs to settlement!
    router.push("/settings");
    for _ in 0..35 {
        app.step_animations(1.0 / 60.0);
    }
    app.render_frame().expect("settings frame");
    assert!(!is_visible_label(&app, "Home view"));
    assert!(is_visible_label(&app, "Settings view"));

    // Navigate back to `/`!
    router.back();
    for _ in 0..35 {
        app.step_animations(1.0 / 60.0);
    }
    app.render_frame().expect("back home frame");
    assert!(is_visible_label(&app, "Home view"));
    assert!(!is_visible_label(&app, "Settings view"));
}

#[cfg(feature = "ui")]
#[test]
fn all_transition_presets_and_custom_spec_produce_valid_styles_and_key_roundtrips() {
    use crate::{TransitionFrame, TransitionKind, TransitionSpec, TransitionStyle};
    use iney_core::SpringConfig;
    use iney_math::Transform2D;

    for &kind in TransitionKind::ALL {
        assert_eq!(TransitionKind::from_key(kind.as_key()), Some(kind));
        assert_ne!(kind.label(), "");

        for dir in [
            NavDirection::Forward,
            NavDirection::Back,
            NavDirection::Replace,
        ] {
            // Across the entire simultaneous spring sweep (`p_in = s`, `p_out = 1 - s`),
            // incoming and outgoing screens MUST NEVER overlap (`min(in_op, out_op) == 0.0`).
            for step in 0..=100_u32 {
                let s = (step as f32) / 100.0;
                let st_in = kind.evaluate(TransitionFrame {
                    progress: s,
                    entering: true,
                    direction: dir,
                });
                let st_out = kind.evaluate(TransitionFrame {
                    progress: 1.0 - s,
                    entering: false,
                    direction: dir,
                });
                assert!((0.0..=1.0).contains(&st_in.opacity));
                assert!((0.0..=1.0).contains(&st_out.opacity));
                let overlap = st_in.opacity.min(st_out.opacity);
                assert!(
                    overlap <= 1e-6,
                    "{kind:?} ({dir:?}) overlapped at s={s:.2}: in={} out={}",
                    st_in.opacity,
                    st_out.opacity
                );
            }

            // Settled entering screen (p = 1.0) MUST be exact opacity 1.0 & identity transform!
            let settled = kind.evaluate(TransitionFrame {
                progress: 1.0,
                entering: true,
                direction: dir,
            });
            assert!((settled.opacity - 1.0).abs() < 1e-4);
            assert!(
                (settled.transform.m[0] - 1.0).abs() < 1e-4
                    && (settled.transform.m[3] - 1.0).abs() < 1e-4
                    && settled.transform.m[4].abs() < 1e-3
                    && settled.transform.m[5].abs() < 1e-3
            );
        }
    }

    // Verify DepthPush directional asymmetry (Forward slides from +X, Back emerges from -X + scale).
    let depth_fwd_in = TransitionKind::DepthPush.evaluate(TransitionFrame {
        progress: 0.0,
        entering: true,
        direction: NavDirection::Forward,
    });
    assert!(depth_fwd_in.transform.m[4] > 40.0);

    let depth_back_in = TransitionKind::DepthPush.evaluate(TransitionFrame {
        progress: 0.0,
        entering: true,
        direction: NavDirection::Back,
    });
    assert!(depth_back_in.transform.m[4] < -10.0);
    assert!(depth_back_in.transform.m[0] < 0.99);

    // Custom TransitionSpec.
    let custom = TransitionSpec::custom(SpringConfig::SNAPPY, |f| TransitionStyle {
        opacity: f.progress,
        transform: Transform2D::rotate((1.0 - f.progress) * 0.05),
    });
    let st = custom.evaluate(TransitionFrame {
        progress: 0.5,
        entering: true,
        direction: NavDirection::Forward,
    });
    assert!((st.opacity - 0.5).abs() < 1e-5);
    assert!(st.transform.m[1].abs() > 0.01);
}

#[test]
fn router_regressions_n1_through_n4() {
    // N1: Exact path beats trailing wildcard regardless of registration order.
    for reversed in [false, true] {
        let router = Router::new("/files");
        if reversed {
            router
                .route("nested", "/files/*rest")
                .route("index", "/files");
        } else {
            router
                .route("index", "/files")
                .route("nested", "/files/*rest");
        }
        assert_eq!(router.current_match().expect("match").id, "index");
    }

    // N2: URL inside query parameter never alters the path.
    let loc2 = RouteLocation::parse("/preview?url=https://example.org/a");
    assert_eq!(loc2.path, "/preview");
    assert_eq!(loc2.query.get("url"), Some("https://example.org/a"));

    // N3: Root HTTPS URL preserves query & fragment cleanly.
    let loc3 = RouteLocation::parse("https://example.org?lang=ru#top");
    assert_eq!(loc3.to_uri_string(), "/?lang=ru#top");

    // N4: restore() enforces max_history while preserving active entry (tail AND middle).
    let r_tail = Router::new("/");
    r_tail.max_history(2);
    r_tail.restore(&RouterSnapshot {
        entries: vec!["/a".into(), "/b".into(), "/c".into()],
        index: 2,
    });
    assert_eq!(r_tail.history_len(), 2);
    assert_eq!(r_tail.location().path, "/c");

    let r_mid = Router::new("/");
    r_mid.max_history(2);
    r_mid.restore(&RouterSnapshot {
        entries: vec!["/a".into(), "/b".into(), "/c".into()],
        index: 1,
    });
    assert_eq!(r_mid.history_len(), 2);
    assert_eq!(r_mid.location().path, "/b");
}

#[cfg(feature = "ui")]
#[test]
fn router_regressions_n5_n6_n7() {
    use crate::{RoutePanel, TransitionKind, router_outlet, router_outlet_dynamic};
    use iney_core::{
        HeadlessApp, Scene, col, has_active_animations, reset_animations, tick_animations,
    };
    use iney_math::{Color, Point, Size};
    use iney_reactive::{create_signal, reset_runtime};

    // N5: Instant `TransitionKind::None` schedules zero animation ticks.
    reset_runtime();
    reset_animations();
    let r5 = Router::new("/a");
    r5.route("a", "/a").route("b", "/b");
    let mut s5 = Scene::new(Size::new(320.0, 200.0), 1.0);
    let root5 = router_outlet(
        &r5,
        TransitionKind::None,
        || false,
        vec![("a", col()), ("b", col())],
    )
    .mount(&mut s5);
    s5.set_root(root5);
    s5.apply_patches();
    assert!(!has_active_animations());
    r5.push("/b");
    s5.apply_patches();
    assert!(!has_active_animations());

    // N6: Transparent incoming panel during `Fade` cannot receive clicks.
    reset_runtime();
    reset_animations();
    let r6 = Router::new("/a");
    r6.route("a", "/a").route("b", "/b");
    let r6_ui = r6.clone();
    let clicked = create_signal(false);
    let mut app6 = HeadlessApp::new(320, 200, 1.0, Color::BLACK, move |_, _| {
        col().w_full().h_full().child(router_outlet(
            &r6_ui,
            TransitionKind::Fade,
            || false,
            vec![
                ("a", col().w_full().h_full().bg(Color::WHITE)),
                (
                    "b",
                    col()
                        .w_full()
                        .h_full()
                        .bg(Color::BLACK)
                        .on_click(move || clicked.set(true)),
                ),
            ],
        ))
    });
    app6.render_frame().expect("n6 f1");
    r6.push("/b");
    app6.step_animations(1.0 / 60.0);
    app6.render_frame().expect("n6 f2");
    app6.click(Point::new(160.0, 100.0));
    assert!(!clicked.get());

    // N7: Mixed transition (`Fade` exit + per-route `None` enter) never overlaps visible panels.
    reset_runtime();
    reset_animations();
    let r7 = Router::new("/a");
    r7.route("a", "/a").route("b", "/b");
    let mut s7 = Scene::new(Size::new(320.0, 200.0), 1.0);
    let root7 = router_outlet_dynamic(
        &r7,
        || TransitionKind::Fade,
        || false,
        vec![
            RoutePanel::new("a", col()),
            RoutePanel::new("b", col()).with_transition(TransitionKind::None),
        ],
    )
    .mount(&mut s7);
    s7.set_root(root7);
    s7.apply_patches();
    r7.push("/b");
    tick_animations(1.0 / 60.0, false);
    s7.apply_patches();
    let visible_opaque = s7
        .node(root7)
        .expect("root7")
        .children
        .iter()
        .filter_map(|&id| s7.node(id))
        .filter(|n| n.is_visible() && n.style.opacity > 0.005)
        .count();
    assert!(visible_opaque <= 1);
}

#[test]
fn router_async_guards_redirect_cancel_navigating_flag_and_stale_guard() {
    use iney_runtime::{LocalExecutor, Reactor, sleep};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let authed = Arc::new(AtomicBool::new(false));
    let router = Router::new("/");
    router
        .route("home", "/")
        .route("secret", "/secret")
        .route("login", "/login")
        .route("slow", "/slow")
        .route("fast", "/fast");

    {
        let auth = Arc::clone(&authed);
        router.before_each_async(move |_from, to| {
            let auth = Arc::clone(&auth);
            async move {
                match to.path.as_str() {
                    "/secret" => {
                        sleep(Duration::from_millis(8)).await;
                        if auth.load(Ordering::Acquire) {
                            GuardDecision::Allow
                        } else {
                            GuardDecision::Redirect(
                                RouteLocation::new("/login").with_query("next", "/secret"),
                            )
                        }
                    }
                    "/slow" => {
                        sleep(Duration::from_millis(60)).await;
                        GuardDecision::Allow
                    }
                    "/fast" => {
                        sleep(Duration::from_millis(5)).await;
                        GuardDecision::Allow
                    }
                    "/forbidden" => {
                        sleep(Duration::from_millis(5)).await;
                        GuardDecision::Cancel
                    }
                    _ => GuardDecision::Allow,
                }
            }
        });
    }

    let mut reactor = Reactor::new().expect("reactor");
    let mut exec = LocalExecutor::new(Some(reactor.waker()));
    let mut events = Vec::new();

    // 1. Async guard redirects `/secret` -> `/login?next=%2Fsecret` while reporting `navigating()`.
    let out1 = Rc::new(RefCell::new(None::<NavOutcome>));
    let out1_cap = Rc::clone(&out1);
    let r1 = router.clone();
    let _h1 = exec.spawn(async move {
        let res = r1.push_async("/secret").await;
        *out1_cap.borrow_mut() = Some(res);
    });
    let _ = exec.tick();
    assert!(
        router.navigating(),
        "router must report navigating() while async guard awaits"
    );

    let start = Instant::now();
    while out1.borrow().is_none() && start.elapsed() < Duration::from_secs(2) {
        let _ = exec.tick();
        if out1.borrow().is_some() {
            break;
        }
        let _ = reactor.poll(
            &mut events,
            exec.next_timeout().or(Some(Duration::from_millis(5))),
        );
    }
    assert!(!router.navigating());
    assert_eq!(
        out1.borrow().clone(),
        Some(NavOutcome::Committed(
            RouteLocation::new("/login").with_query("next", "/secret")
        ))
    );

    // 2. Async cancel keeps current route unchanged.
    let out2 = Rc::new(RefCell::new(None::<NavOutcome>));
    let out2_cap = Rc::clone(&out2);
    let r2 = router.clone();
    let _h2 = exec.spawn(async move {
        *out2_cap.borrow_mut() = Some(r2.push_async("/forbidden").await);
    });
    let start = Instant::now();
    while out2.borrow().is_none() && start.elapsed() < Duration::from_secs(2) {
        let _ = exec.tick();
        if out2.borrow().is_some() {
            break;
        }
        let _ = reactor.poll(
            &mut events,
            exec.next_timeout().or(Some(Duration::from_millis(5))),
        );
    }
    assert_eq!(out2.borrow().clone(), Some(NavOutcome::Blocked));
    assert_eq!(router.location().path, "/login");

    // 3. Stale-navigation safety: `/slow` starts first (60ms), `/fast` starts second (5ms).
    //    `/fast` commits and `/slow` is discarded as Blocked when it resolves!
    let slow_out = Rc::new(RefCell::new(None::<NavOutcome>));
    let fast_out = Rc::new(RefCell::new(None::<NavOutcome>));
    let slow_cap = Rc::clone(&slow_out);
    let fast_cap = Rc::clone(&fast_out);
    let r_slow = router.clone();
    let r_fast = router.clone();
    let _hs = exec.spawn(async move {
        *slow_cap.borrow_mut() = Some(r_slow.push_async("/slow").await);
    });
    let _ = exec.tick();
    let _hf = exec.spawn(async move {
        *fast_cap.borrow_mut() = Some(r_fast.push_async("/fast").await);
    });
    let start = Instant::now();
    while (slow_out.borrow().is_none() || fast_out.borrow().is_none())
        && start.elapsed() < Duration::from_secs(2)
    {
        let _ = exec.tick();
        if slow_out.borrow().is_some() && fast_out.borrow().is_some() {
            break;
        }
        let _ = reactor.poll(
            &mut events,
            exec.next_timeout().or(Some(Duration::from_millis(5))),
        );
    }
    assert_eq!(
        fast_out.borrow().clone(),
        Some(NavOutcome::Committed(RouteLocation::new("/fast")))
    );
    assert_eq!(
        slow_out.borrow().clone(),
        Some(NavOutcome::Blocked),
        "stale slower navigation must never overwrite newer navigation"
    );
    assert_eq!(router.location().path, "/fast");
    assert!(!router.navigating());
}

#[test]
fn encoded_static_route_pattern_matches_self_and_decoded_path() {
    let encoded = RoutePattern::compile("/my%20notes/100%25");
    assert!(
        encoded.matches(encoded.as_str()).is_some(),
        "compiled pattern must match its own normalized string"
    );
    assert!(encoded.matches("/my%20notes/100%25").is_some());
    assert!(encoded.matches("/my notes/100%").is_some());
    assert!(encoded.matches("/my_notes/100%").is_none());

    // Encoded slash stays inside a single segment rather than matching two segments.
    let slash = RoutePattern::compile("/a%2Fb");
    assert!(slash.matches("/a%2Fb").is_some());
    assert!(slash.matches("/a/b").is_none());
}

#[test]
fn max_history_trims_existing_stack_immediately_and_syncs_signals() {
    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let r = Router::new("/a");
    r.push("/b");
    r.push("/c");
    r.back();
    assert_eq!(r.location().path, "/b");
    assert_eq!(r.history_len(), 3);
    assert!(r.can_back());
    assert!(r.can_forward());

    let seq_before = r.nav_seq();
    r.max_history(1);
    assert_eq!(r.history_len(), 1);
    assert_eq!(r.location().path, "/b");
    assert!(!r.can_back());
    assert!(!r.can_forward());
    assert_eq!(r.snapshot().entries, vec!["/b"]);
    assert_eq!(r.snapshot().index, 0);
    assert!(r.nav_seq() > seq_before);

    // Trimming to 2 while positioned in the middle preserves active entry and valid neighbor.
    let r2 = Router::new("/a");
    r2.push("/b");
    r2.push("/c");
    r2.push("/d");
    r2.go(-2); // at /b (index 1)
    r2.max_history(2);
    assert_eq!(r2.history_len(), 2);
    assert_eq!(r2.location().path, "/b");
    assert!(r2.can_back());
    assert!(!r2.can_forward());
}

#[test]
fn history_redirect_does_not_reinvoke_guards_on_approved_target() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let archive_hits = Arc::new(AtomicUsize::new(0));
    let archive_hits_g = Arc::clone(&archive_hits);

    let r = Router::new("/old");
    r.push("/current");
    r.before_each(move |_from, to| {
        if to.path == "/old" {
            GuardDecision::Redirect(RouteLocation::new("/archive"))
        } else if to.path == "/archive" {
            archive_hits_g.fetch_add(1, Ordering::SeqCst);
            GuardDecision::Allow
        } else {
            GuardDecision::Allow
        }
    });

    let outcome = r.back();
    assert_eq!(
        outcome,
        NavOutcome::Committed(RouteLocation::new("/archive"))
    );
    assert_eq!(r.location().path, "/archive");
    assert_eq!(
        archive_hits.load(Ordering::SeqCst),
        1,
        "guard for already-approved redirect target must fire exactly once"
    );
}

#[test]
fn deep_link_policy_blocks_disallowed_schemes_hosts_and_opaque_uris() {
    #[cfg(feature = "reactive")]
    iney_reactive::reset_runtime();

    let r = Router::new("/home");
    // Default policy rejects javascript:/file:/data: even without custom allowlist.
    assert_eq!(r.open_url("javascript:alert(1)"), NavOutcome::Blocked);
    assert_eq!(r.open_url("file:///etc/passwd"), NavOutcome::Blocked);
    assert_eq!(r.open_url("data:text/html,hi"), NavOutcome::Blocked);
    assert_eq!(r.location().path, "/home");

    // Strict allowlist for custom scheme + trusted HTTPS host.
    r.set_deep_link_policy(
        crate::DeepLinkPolicy::allow_schemes(["iney", "https"])
            .with_allowed_hosts(["app.iney.dev"]),
    );
    assert_eq!(
        r.open_url("https://evil.example/chat/1"),
        NavOutcome::Blocked
    );
    assert_eq!(
        r.open_url("http://app.iney.dev/chat/1"),
        NavOutcome::Blocked
    );
    assert_eq!(r.open_url("/relative/blocked"), NavOutcome::Blocked);
    assert_eq!(
        r.open_url("https://app.iney.dev/chat/42?tab=media"),
        NavOutcome::Committed(RouteLocation::parse("/chat/42?tab=media"))
    );
    assert_eq!(
        r.open_url("iney://settings"),
        NavOutcome::Committed(RouteLocation::new("/settings"))
    );

    // TypedRouter enforces the same policy and returns Blocked without navigating to fallback.
    let typed = TypedRouter::new(AppRoute::Home).with_deep_link_policy(
        crate::DeepLinkPolicy::allow_schemes(["iney"]).with_allowed_hosts(["app.iney.dev"]),
    );
    assert_eq!(
        typed.open_url("https://evil.com/chat/9"),
        NavOutcome::Blocked
    );
    assert_eq!(typed.current(), AppRoute::Home);
    assert!(matches!(
        typed.open_url("iney://chat/9"),
        NavOutcome::Committed(_)
    ));
    assert_eq!(typed.current(), AppRoute::Chat { id: 9, tab: None });
}
